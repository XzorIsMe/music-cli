use crate::core::audio::PcmBlock;
use crate::core::audio::shared::OutputSharedState;
use crate::core::types::{OutputFormatInfo, OutputMode};
use crossbeam_channel::bounded;
use ringbuf::traits::{Consumer, Producer};
use ringbuf::{HeapCons, HeapProd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use wasapi::{
    DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat, initialize_mta,
};

pub struct ExclusiveOutput {
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    info: OutputFormatInfo,
}

impl ExclusiveOutput {
    pub fn open_by_name(
        name: Option<&str>,
        cons: HeapCons<PcmBlock>,
        analysis_prod: HeapProd<(f32, f32)>,
        shared: Arc<OutputSharedState>,
    ) -> Result<Self, String> {
        let target_name = name.map(|s| s.to_string());
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_bg = stop_flag.clone();
        let (init_tx, init_rx) = bounded::<Result<OutputFormatInfo, String>>(1);

        let handle = std::thread::Builder::new()
            .name("wasapi-exclusive".into())
            .spawn(move || {
                let _ = initialize_mta();

                let setup = (|| -> Result<_, String> {
                    let device = find_wasapi_device(target_name.as_deref())?;
                    let dev_name = device
                        .get_friendlyname()
                        .unwrap_or_else(|_| "WASAPI Exclusive".to_string());

                    let mut audio_client = device
                        .get_iaudioclient()
                        .map_err(|e| format!("WASAPI IAudioClient: {e}"))?;

                    let candidates = [
                        WaveFormat::new(32, 24, SampleType::Int, 48_000, 2, None),
                        WaveFormat::new(32, 32, SampleType::Float, 48_000, 2, None),
                        WaveFormat::new(16, 16, SampleType::Int, 48_000, 2, None),
                        WaveFormat::new(32, 24, SampleType::Int, 44_100, 2, None),
                        WaveFormat::new(16, 16, SampleType::Int, 44_100, 2, None),
                    ];

                    let mut chosen: Option<WaveFormat> = None;
                    for fmt in candidates {
                        if let Ok(supported) = audio_client.is_supported_exclusive_with_quirks(&fmt)
                        {
                            chosen = Some(supported);
                            break;
                        }
                    }
                    let wave_fmt = chosen.ok_or_else(|| {
                        "Устройство не поддерживает WASAPI Exclusive (или занято)".to_string()
                    })?;

                    let sample_rate = wave_fmt.get_samplespersec();
                    let channels = wave_fmt.get_nchannels();
                    let bits = wave_fmt.get_bitspersample();
                    let is_float = matches!(wave_fmt.get_subformat(), Ok(SampleType::Float));

                    let (def_time, min_time) = audio_client
                        .get_device_period()
                        .map_err(|e| format!("WASAPI period: {e}"))?;
                    let period = def_time.max(min_time);

                    let mode = StreamMode::EventsExclusive { period_hns: period };
                    audio_client
                        .initialize_client(&wave_fmt, Direction::Render, mode, None)
                        .map_err(|e| format!("Exclusive занят или недоступен: {e}"))?;

                    let h_event = audio_client
                        .set_get_eventhandle()
                        .map_err(|e| format!("WASAPI event handle: {e}"))?;
                    let render_client = audio_client
                        .get_audiorenderclient()
                        .map_err(|e| format!("WASAPI render client: {e}"))?;
                    let buffer_frames = audio_client
                        .get_buffer_size()
                        .map_err(|e| format!("WASAPI buffer count: {e}"))?
                        as usize;

                    audio_client
                        .start_stream()
                        .map_err(|e| format!("WASAPI start_stream: {e}"))?;

                    let info = OutputFormatInfo {
                        device_name: dev_name,
                        sample_rate,
                        channels,
                        mode: OutputMode::Exclusive,
                    };

                    Ok((
                        info,
                        audio_client,
                        h_event,
                        render_client,
                        buffer_frames,
                        sample_rate,
                        channels,
                        bits,
                        is_float,
                    ))
                })();

                let (
                    info,
                    audio_client,
                    h_event,
                    render_client,
                    buffer_frames,
                    sample_rate,
                    channels,
                    bits,
                    is_float,
                ) = match setup {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };

                let _ = init_tx.send(Ok(info));

                let mut cons = cons;
                let mut analysis_prod = analysis_prod;
                let mut current_block: Option<PcmBlock> = None;
                let mut block_idx = 0usize;
                let mut smoothed_gain = 0.0f32;
                let ramp_step = 1.0 / ((sample_rate as f32 * 0.008).max(1.0));
                let frame_bytes = (bits as usize / 8) * channels as usize;
                let mut raw_buf = vec![0u8; buffer_frames * frame_bytes];

                while !stop_bg.load(Ordering::Relaxed) {
                    if h_event.wait_for_event(100).is_err() {
                        continue;
                    }
                    if stop_bg.load(Ordering::Relaxed) {
                        break;
                    }
                    raw_buf.fill(0);
                    for f in 0..buffer_frames {
                        let (l, r) = pull_stereo_frame(
                            &mut cons,
                            &mut analysis_prod,
                            &shared,
                            &mut current_block,
                            &mut block_idx,
                            &mut smoothed_gain,
                            ramp_step,
                        );
                        let off = f * frame_bytes;
                        if is_float && bits == 32 {
                            raw_buf[off..off + 4].copy_from_slice(&l.to_le_bytes());
                            if channels >= 2 {
                                raw_buf[off + 4..off + 8].copy_from_slice(&r.to_le_bytes());
                            }
                        } else if bits == 32 {
                            let li = ((l * 8_388_607.0).clamp(-8_388_608.0, 8_388_607.0) as i32) << 8;
                            let ri = ((r * 8_388_607.0).clamp(-8_388_608.0, 8_388_607.0) as i32) << 8;
                            raw_buf[off..off + 4].copy_from_slice(&li.to_le_bytes());
                            if channels >= 2 {
                                raw_buf[off + 4..off + 8].copy_from_slice(&ri.to_le_bytes());
                            }
                        } else if bits == 16 {
                            let li = (l * i16::MAX as f32).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
                            let ri = (r * i16::MAX as f32).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
                            raw_buf[off..off + 2].copy_from_slice(&li.to_le_bytes());
                            if channels >= 2 {
                                raw_buf[off + 2..off + 4].copy_from_slice(&ri.to_le_bytes());
                            }
                        }
                    }
                    let _ = render_client.write_to_device(&raw_buf, None);
                }

                let _ = audio_client.stop_stream();
            })
            .map_err(|e| format!("Не удалось запустить поток WASAPI Exclusive: {e}"))?;

        match init_rx.recv() {
            Ok(Ok(info)) => Ok(Self {
                stop_flag,
                handle: Some(handle),
                info,
            }),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => {
                let _ = handle.join();
                Err("Поток WASAPI Exclusive завершился неожиданно".to_string())
            }
        }
    }

    pub fn info(&self) -> &OutputFormatInfo {
        &self.info
    }
}

impl Drop for ExclusiveOutput {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn find_wasapi_device(name: Option<&str>) -> Result<wasapi::Device, String> {
    let enumerator = DeviceEnumerator::new().map_err(|e| format!("WASAPI enumerator: {e}"))?;
    if let Some(target) = name
        && let Ok(coll) = enumerator.get_device_collection(Direction::Render)
        && let Ok(count) = coll.get_nbr_devices()
    {
        for i in 0..count {
            if let Ok(dev) = coll.get_device_at_index(i)
                && dev.get_friendlyname().ok().as_deref() == Some(target)
            {
                return Ok(dev);
            }
        }
    }
    enumerator
        .get_default_device(Direction::Render)
        .map_err(|e| format!("WASAPI default device: {e}"))
}

#[inline]
fn pull_stereo_frame(
    cons: &mut HeapCons<PcmBlock>,
    analysis_prod: &mut HeapProd<(f32, f32)>,
    shared: &OutputSharedState,
    current_block: &mut Option<PcmBlock>,
    block_idx: &mut usize,
    smoothed_gain: &mut f32,
    ramp_step: f32,
) -> (f32, f32) {
    let active_gen = shared.active_generation.load(Ordering::Acquire);
    let paused = shared.paused.load(Ordering::Acquire);
    let target_gain = if paused { 0.0 } else { shared.target_gain() };

    if (*smoothed_gain - target_gain).abs() <= ramp_step {
        *smoothed_gain = target_gain;
    } else if *smoothed_gain < target_gain {
        *smoothed_gain += ramp_step;
    } else {
        *smoothed_gain -= ramp_step;
    }

    if paused && *smoothed_gain <= 0.0001 {
        return (0.0, 0.0);
    }

    loop {
        if let Some(b) = current_block.as_ref() {
            if b.generation != active_gen || *block_idx >= b.valid_frames {
                *current_block = None;
                *block_idx = 0;
            } else {
                break;
            }
        }
        match cons.try_pop() {
            Some(b) => {
                if b.generation != active_gen {
                    continue;
                }
                if b.is_track_end {
                    shared.ended_generation.store(b.generation, Ordering::Release);
                    return (0.0, 0.0);
                }
                shared.current_track_id.store(b.track_id, Ordering::Relaxed);
                shared.position_ms.store(b.start_ms, Ordering::Relaxed);
                *current_block = Some(b);
                *block_idx = 0;
                break;
            }
            None => {
                if !paused {
                    shared.underruns.fetch_add(1, Ordering::Relaxed);
                }
                return (0.0, 0.0);
            }
        }
    }

    if let Some(b) = current_block.as_ref() {
        let idx = *block_idx * 2;
        let l = (b.samples[idx] * *smoothed_gain).clamp(-1.0, 1.0);
        let r = (b.samples[idx + 1] * *smoothed_gain).clamp(-1.0, 1.0);
        *block_idx += 1;
        let _ = analysis_prod.try_push((l, r));
        (l, r)
    } else {
        (0.0, 0.0)
    }
}
