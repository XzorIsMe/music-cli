use crate::core::audio::PcmBlock;
use crate::core::types::{OutputFormatInfo, OutputMode};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, Stream, StreamConfig};
use ringbuf::{HeapCons, HeapProd};
use ringbuf::traits::{Consumer, Producer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

pub struct OutputSharedState {
    pub active_generation: AtomicU64,
    pub ended_generation: AtomicU64,
    pub current_track_id: AtomicU64,
    pub position_ms: AtomicU64,
    pub underruns: AtomicU64,
    pub paused: AtomicBool,
    volume_bits: AtomicU32,
}

impl OutputSharedState {
    pub fn new(initial_volume: f32) -> Self {
        Self {
            active_generation: AtomicU64::new(0),
            ended_generation: AtomicU64::new(0),
            current_track_id: AtomicU64::new(0),
            position_ms: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            paused: AtomicBool::new(true),
            volume_bits: AtomicU32::new(initial_volume.clamp(0.0, 1.0).to_bits()),
        }
    }

    pub fn set_volume(&self, v: f32) {
        self.volume_bits
            .store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn volume_linear_ui(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    /// Logarithmic gain curve for natural loudness control (unity at 1.0).
    #[inline]
    pub fn target_gain(&self) -> f32 {
        let v = self.volume_linear_ui();
        if v <= 0.001 {
            0.0
        } else if v >= 0.999 {
            1.0
        } else {
            // -50 dB..0 dB curve
            let db = (v - 1.0) * 50.0;
            10.0f32.powf(db / 20.0)
        }
    }
}

pub fn list_output_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devs) = host.output_devices() else {
        return Vec::new();
    };
    devs.filter_map(|d| d.description().ok().map(|desc| desc.name().to_string()))
        .collect()
}

pub struct SharedOutput {
    _stream: Stream,
    info: OutputFormatInfo,
}

impl SharedOutput {
    pub fn open_by_name(
        name: Option<&str>,
        cons: HeapCons<PcmBlock>,
        analysis_prod: HeapProd<(f32, f32)>,
        shared: Arc<OutputSharedState>,
    ) -> Result<Self, String> {
        let host = cpal::default_host();
        let device = if let Some(target) = name {
            host.output_devices()
                .ok()
                .and_then(|mut iter| {
                    iter.find(|d| {
                        d.description()
                            .map(|desc| desc.name() == target)
                            .unwrap_or(false)
                    })
                })
                .or_else(|| host.default_output_device())
        } else {
            host.default_output_device()
        }
        .ok_or_else(|| "Аудиоустройство вывода не найдено".to_string())?;

        Self::open_device(device, cons, analysis_prod, shared)
    }

    pub fn open_device(
        device: Device,
        cons: HeapCons<PcmBlock>,
        analysis_prod: HeapProd<(f32, f32)>,
        shared: Arc<OutputSharedState>,
    ) -> Result<Self, String> {
        let dev_name = device
            .description()
            .map(|d| d.name().to_string())
            .unwrap_or_else(|_| "Default Output".to_string());
        let default_cfg = device
            .default_output_config()
            .map_err(|e| format!("Не удалось получить конфигурацию аудио: {e}"))?;

        let sample_format = default_cfg.sample_format();
        let config: StreamConfig = default_cfg.into();
        let channels = config.channels.min(2);
        let sample_rate = config.sample_rate;

        let info = OutputFormatInfo {
            device_name: dev_name,
            sample_rate,
            channels,
            mode: OutputMode::Shared,
        };

        let mut engine_cb = CallbackState {
            cons,
            analysis_prod,
            shared,
            channels: config.channels as usize,
            in_channels: channels as usize,
            current_block: None,
            block_frame_idx: 0,
            smoothed_gain: 0.0,
            ramp_step: 1.0 / ((sample_rate as f32 * 0.008).max(1.0)), // ~8 ms click-free ramp
            was_starved: false,
        };

        let err_fn = |_err| {};

        let stream = match sample_format {
            SampleFormat::F32 => device
                .build_output_stream(
                    config,
                    move |data: &mut [f32], _| engine_cb.fill_f32(data),
                    err_fn,
                    None,
                )
                .map_err(|e| format!("Ошибка открытия F32 потока: {e}"))?,
            SampleFormat::F64 => device
                .build_output_stream(
                    config,
                    move |data: &mut [f64], _| engine_cb.fill_f64(data),
                    err_fn,
                    None,
                )
                .map_err(|e| format!("Ошибка открытия F64 потока: {e}"))?,
            SampleFormat::I32 => device
                .build_output_stream(
                    config,
                    move |data: &mut [i32], _| engine_cb.fill_i32(data),
                    err_fn,
                    None,
                )
                .map_err(|e| format!("Ошибка открытия I32 потока: {e}"))?,
            SampleFormat::I16 => device
                .build_output_stream(
                    config,
                    move |data: &mut [i16], _| engine_cb.fill_i16(data),
                    err_fn,
                    None,
                )
                .map_err(|e| format!("Ошибка открытия I16 потока: {e}"))?,
            SampleFormat::U16 => device
                .build_output_stream(
                    config,
                    move |data: &mut [u16], _| engine_cb.fill_u16(data),
                    err_fn,
                    None,
                )
                .map_err(|e| format!("Ошибка открытия U16 потока: {e}"))?,
            other => return Err(format!("Неподдерживаемый формат вывода: {other:?}")),
        };

        stream
            .play()
            .map_err(|e| format!("Не удалось запустить поток вывода: {e}"))?;

        Ok(Self {
            _stream: stream,
            info,
        })
    }

    pub fn info(&self) -> &OutputFormatInfo {
        &self.info
    }
}

struct CallbackState {
    cons: HeapCons<PcmBlock>,
    analysis_prod: HeapProd<(f32, f32)>,
    shared: Arc<OutputSharedState>,
    channels: usize,
    in_channels: usize,
    current_block: Option<PcmBlock>,
    block_frame_idx: usize,
    smoothed_gain: f32,
    ramp_step: f32,
    was_starved: bool,
}

impl CallbackState {
    #[inline]
    fn next_stereo_frame(&mut self) -> (f32, f32) {
        let active_gen = self.shared.active_generation.load(Ordering::Acquire);
        let paused = self.shared.paused.load(Ordering::Acquire);
        let target_gain = if paused {
            0.0
        } else {
            self.shared.target_gain()
        };

        // Smooth gain ramp to prevent clicks on pause/resume/volume change
        if (self.smoothed_gain - target_gain).abs() <= self.ramp_step {
            self.smoothed_gain = target_gain;
        } else if self.smoothed_gain < target_gain {
            self.smoothed_gain += self.ramp_step;
        } else {
            self.smoothed_gain -= self.ramp_step;
        }

        if paused && self.smoothed_gain <= 0.0001 {
            return (0.0, 0.0);
        }

        // Discard stale generation blocks
        loop {
            if let Some(ref b) = self.current_block {
                if b.generation != active_gen || self.block_frame_idx >= b.valid_frames {
                    self.current_block = None;
                    self.block_frame_idx = 0;
                } else {
                    break;
                }
            }

            match self.cons.try_pop() {
                Some(b) => {
                    if b.generation != active_gen {
                        continue;
                    }
                    if b.is_track_end {
                        self.shared
                            .ended_generation
                            .store(b.generation, Ordering::Release);
                        return (0.0, 0.0);
                    }
                    self.shared
                        .current_track_id
                        .store(b.track_id, Ordering::Relaxed);
                    self.shared
                        .position_ms
                        .store(b.start_ms, Ordering::Relaxed);
                    self.current_block = Some(b);
                    self.block_frame_idx = 0;
                    if self.was_starved {
                        self.smoothed_gain = 0.0;
                        self.was_starved = false;
                    }
                    break;
                }
                None => {
                    if !paused {
                        if !self.was_starved {
                            self.shared.underruns.fetch_add(1, Ordering::Relaxed);
                            self.was_starved = true;
                        }
                    }
                    return (0.0, 0.0);
                }
            }
        }

        if let Some(ref b) = self.current_block {
            let idx = self.block_frame_idx * self.in_channels;
            let (l, r) = if self.in_channels == 2 {
                (b.samples[idx], b.samples[idx + 1])
            } else {
                let m = b.samples[idx];
                (m, m)
            };
            self.block_frame_idx += 1;
            let g = self.smoothed_gain;
            let out_l = (l * g).clamp(-1.0, 1.0);
            let out_r = (r * g).clamp(-1.0, 1.0);
            // Lock-free push to FFT analyzer; drops silently if analyzer lags
            let _ = self.analysis_prod.try_push((out_l, out_r));
            (out_l, out_r)
        } else {
            (0.0, 0.0)
        }
    }

    fn fill_f32(&mut self, data: &mut [f32]) {
        let ch = self.channels.max(1);
        for frame in data.chunks_mut(ch) {
            let (l, r) = self.next_stereo_frame();
            if ch >= 2 {
                frame[0] = l;
                frame[1] = r;
                for s in frame.iter_mut().skip(2) {
                    *s = 0.0;
                }
            } else {
                frame[0] = (l + r) * 0.5;
            }
        }
    }

    fn fill_f64(&mut self, data: &mut [f64]) {
        let ch = self.channels.max(1);
        for frame in data.chunks_mut(ch) {
            let (l, r) = self.next_stereo_frame();
            if ch >= 2 {
                frame[0] = l as f64;
                frame[1] = r as f64;
                for s in frame.iter_mut().skip(2) {
                    *s = 0.0;
                }
            } else {
                frame[0] = ((l + r) * 0.5) as f64;
            }
        }
    }

    fn fill_i32(&mut self, data: &mut [i32]) {
        let ch = self.channels.max(1);
        let scale = i32::MAX as f64;
        for frame in data.chunks_mut(ch) {
            let (l, r) = self.next_stereo_frame();
            let li = (l as f64 * scale).clamp(i32::MIN as f64, i32::MAX as f64) as i32;
            let ri = (r as f64 * scale).clamp(i32::MIN as f64, i32::MAX as f64) as i32;
            if ch >= 2 {
                frame[0] = li;
                frame[1] = ri;
                for s in frame.iter_mut().skip(2) {
                    *s = 0;
                }
            } else {
                frame[0] = (((l + r) as f64 * 0.5) * scale)
                    .clamp(i32::MIN as f64, i32::MAX as f64) as i32;
            }
        }
    }

    fn fill_i16(&mut self, data: &mut [i16]) {
        let ch = self.channels.max(1);
        for frame in data.chunks_mut(ch) {
            let (l, r) = self.next_stereo_frame();
            let li = (l * i16::MAX as f32) as i16;
            let ri = (r * i16::MAX as f32) as i16;
            if ch >= 2 {
                frame[0] = li;
                frame[1] = ri;
                for s in frame.iter_mut().skip(2) {
                    *s = 0;
                }
            } else {
                frame[0] = (((l + r) * 0.5) * i16::MAX as f32) as i16;
            }
        }
    }

    fn fill_u16(&mut self, data: &mut [u16]) {
        let ch = self.channels.max(1);
        for frame in data.chunks_mut(ch) {
            let (l, r) = self.next_stereo_frame();
            let lu = ((l * 0.5 + 0.5) * u16::MAX as f32) as u16;
            let ru = ((r * 0.5 + 0.5) * u16::MAX as f32) as u16;
            if ch >= 2 {
                frame[0] = lu;
                frame[1] = ru;
                for s in frame.iter_mut().skip(2) {
                    *s = u16::MAX / 2;
                }
            } else {
                frame[0] = ((((l + r) * 0.25) + 0.5) * u16::MAX as f32) as u16;
            }
        }
    }
}
