pub mod decode;
#[cfg(windows)]
pub mod exclusive;
pub mod shared;

use crate::core::types::{
    AudioCommand, AudioEvent, OutputFormatInfo, OutputMode, Playable, PlaybackSnapshot,
    SourceFormatInfo, TrackId, TransportState,
};
use crossbeam_channel::{Receiver, Sender, bounded};
use decode::{DecodeStep, TrackDecoder};
#[cfg(windows)]
use exclusive::ExclusiveOutput;
use ringbuf::HeapRb;
use ringbuf::traits::{Observer, Producer, Split};
use shared::{OutputSharedState, SharedOutput};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::Duration;

pub const BLOCK_FRAMES: usize = 256;
pub const MAX_CHANNELS: usize = 2;

#[allow(dead_code)]
#[derive(Clone)]
pub struct PcmBlock {
    pub generation: u64,
    pub track_id: TrackId,
    pub start_ms: u64,
    pub end_ms: u64,
    pub valid_frames: usize,
    pub is_track_start: bool,
    pub is_track_end: bool,
    pub samples: [f32; BLOCK_FRAMES * MAX_CHANNELS],
}

impl Default for PcmBlock {
    fn default() -> Self {
        Self {
            generation: 0,
            track_id: 0,
            start_ms: 0,
            end_ms: 0,
            valid_frames: 0,
            is_track_start: false,
            is_track_end: false,
            samples: [0.0; BLOCK_FRAMES * MAX_CHANNELS],
        }
    }
}

enum ActiveOutput {
    Shared(SharedOutput),
    #[cfg(windows)]
    Exclusive(ExclusiveOutput),
}

impl ActiveOutput {
    fn info(&self) -> &OutputFormatInfo {
        match self {
            Self::Shared(s) => s.info(),
            #[cfg(windows)]
            Self::Exclusive(e) => e.info(),
        }
    }
}

pub struct AudioEngine {
    pub cmd_tx: Sender<AudioCommand>,
    pub evt_rx: Receiver<AudioEvent>,
    shared_state: Arc<OutputSharedState>,
    snapshot_meta: Arc<std::sync::Mutex<SnapshotMeta>>,
    _control_thread: Option<JoinHandle<()>>,
}

#[derive(Default, Clone)]
struct SnapshotMeta {
    duration_ms: Option<u64>,
    output_format: Option<OutputFormatInfo>,
    source_format: Option<SourceFormatInfo>,
    seekable: bool,
    state: TransportState,
}

impl AudioEngine {
    pub fn start(
        initial_volume: f32,
        initial_device: Option<String>,
        initial_mode: OutputMode,
    ) -> Result<(Self, ringbuf::HeapCons<(f32, f32)>, u32), String> {
        let (cmd_tx, cmd_rx) = bounded::<AudioCommand>(64);
        let (evt_tx, evt_rx) = bounded::<AudioEvent>(128);

        let rb = HeapRb::<PcmBlock>::new(96);
        let (prod, cons) = rb.split();

        let analysis_rb = HeapRb::<(f32, f32)>::new(16384);
        let (analysis_prod, analysis_cons) = analysis_rb.split();

        let shared_state = Arc::new(OutputSharedState::new(initial_volume));
        let snapshot_meta = Arc::new(std::sync::Mutex::new(SnapshotMeta::default()));

        let (prod, analysis_cons, output, fallback_msg) = match open_output_with_fallback(
            initial_device.as_deref(),
            initial_mode,
            cons,
            analysis_prod,
            shared_state.clone(),
        ) {
            Ok((out, msg)) => (prod, analysis_cons, out, msg),
            Err(e) if e.starts_with("EXCLUSIVE_FALLBACK:") => {
                let reason = e.trim_start_matches("EXCLUSIVE_FALLBACK:").to_string();
                let rb2 = HeapRb::<PcmBlock>::new(96);
                let (p2, c2) = rb2.split();
                let arb2 = HeapRb::<(f32, f32)>::new(16384);
                let (ap2, ac2) = arb2.split();
                let sh = SharedOutput::open_by_name(
                    initial_device.as_deref(),
                    c2,
                    ap2,
                    shared_state.clone(),
                )?;
                (
                    p2,
                    ac2,
                    ActiveOutput::Shared(sh),
                    Some(format!("Exclusive недоступен ({reason}) → Shared")),
                )
            }
            Err(e) => return Err(e),
        };

        let out_info = output.info().clone();
        let out_rate = out_info.sample_rate;
        if let Ok(mut m) = snapshot_meta.lock() {
            m.output_format = Some(out_info.clone());
        }
        let _ = evt_tx.send(AudioEvent::DeviceChanged(out_info.clone()));
        if let Some(msg) = fallback_msg {
            let _ = evt_tx.send(AudioEvent::Error {
                message: msg,
                recoverable: true,
            });
        }

        let shared_clone = shared_state.clone();
        let meta_clone = snapshot_meta.clone();

        let handle = std::thread::Builder::new()
            .name("audio-control".into())
            .spawn(move || {
                run_control_loop(cmd_rx, evt_tx, prod, output, shared_clone, meta_clone);
            })
            .map_err(|e| format!("Не удалось запустить аудиопоток: {e}"))?;

        Ok((
            Self {
                cmd_tx,
                evt_rx,
                shared_state,
                snapshot_meta,
                _control_thread: Some(handle),
            },
            analysis_cons,
            out_rate,
        ))
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        let meta = self
            .snapshot_meta
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default();
        let track_raw = self.shared_state.current_track_id.load(Ordering::Relaxed);
        PlaybackSnapshot {
            track_id: if track_raw == 0 { None } else { Some(track_raw) },
            generation: self.shared_state.active_generation.load(Ordering::Relaxed),
            position_ms: self.shared_state.position_ms.load(Ordering::Relaxed),
            duration_ms: meta.duration_ms,
            state: meta.state,
            volume: self.shared_state.volume_linear_ui(),
            underruns: self.shared_state.underruns.load(Ordering::Relaxed),
            output_format: meta.output_format,
            source_format: meta.source_format,
            seekable: meta.seekable,
        }
    }

    pub fn shutdown(&mut self) {
        let _ = self.cmd_tx.send(AudioCommand::Shutdown);
        if let Some(h) = self._control_thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn open_output_with_fallback(
    device_name: Option<&str>,
    _mode: OutputMode,
    cons: ringbuf::HeapCons<PcmBlock>,
    analysis_prod: ringbuf::HeapProd<(f32, f32)>,
    shared: Arc<OutputSharedState>,
) -> Result<(ActiveOutput, Option<String>), String> {
    #[cfg(windows)]
    if _mode == OutputMode::Exclusive {
        // Need fresh split if Exclusive fails, so we try Exclusive on a dedicated check first
        let rb_try = HeapRb::<PcmBlock>::new(96);
        let (_p_dummy, _c_dummy) = rb_try.split();
        match ExclusiveOutput::open_by_name(device_name, cons, analysis_prod, shared.clone()) {
            Ok(excl) => return Ok((ActiveOutput::Exclusive(excl), None)),
            Err(reason) => {
                // Exclusive consumed cons/analysis_prod on error; caller handles fallback cleanly
                return Err(format!("EXCLUSIVE_FALLBACK:{reason}"));
            }
        }
    }

    let sh = SharedOutput::open_by_name(device_name, cons, analysis_prod, shared)?;
    Ok((ActiveOutput::Shared(sh), None))
}

fn run_control_loop(
    cmd_rx: Receiver<AudioCommand>,
    evt_tx: Sender<AudioEvent>,
    mut prod: ringbuf::HeapProd<PcmBlock>,
    mut output: ActiveOutput,
    shared: Arc<OutputSharedState>,
    meta: Arc<std::sync::Mutex<SnapshotMeta>>,
) {
    let mut out_info = output.info().clone();
    let mut current: Option<TrackDecoder> = None;
    let mut current_playable: Option<Playable> = None;
    let mut primed: Option<(Playable, TrackDecoder)> = None;
    let mut generation: u64 = 1;
    let mut playing = false;
    let mut active_track_id: Option<TrackId> = None;
    let mut last_reported_ended_gen: u64 = 0;

    let (icy_tx, icy_rx) = bounded::<String>(16);

    let set_state = |state: TransportState,
                     meta: &Arc<std::sync::Mutex<SnapshotMeta>>,
                     evt_tx: &Sender<AudioEvent>| {
        if let Ok(mut m) = meta.lock() {
            if m.state == state {
                return;
            }
            m.state = state;
        }
        let _ = evt_tx.send(AudioEvent::TransportChanged(state));
    };

    loop {
        // Forward any ICY stream title updates from live radio
        while let Ok(title) = icy_rx.try_recv() {
            let _ = evt_tx.send(AudioEvent::StreamMetadata { title });
        }

        let mut pending_seek: Option<(u64, u64)> = None;
        let mut pending_vol: Option<f32> = None;
        let mut should_exit = false;

        let poll_timeout = if current.is_some() && playing {
            Duration::from_millis(2)
        } else {
            Duration::from_millis(15)
        };

        let first_cmd = if current.is_some() && playing && prod.vacant_len() > 4 {
            cmd_rx.try_recv().ok()
        } else {
            cmd_rx.recv_timeout(poll_timeout).ok()
        };

        let mut cmds = Vec::new();
        if let Some(c) = first_cmd {
            cmds.push(c);
            while let Ok(next) = cmd_rx.try_recv() {
                cmds.push(next);
            }
        }

        for cmd in cmds {
            match cmd {
                AudioCommand::Shutdown => {
                    shared.paused.store(true, Ordering::Release);
                    should_exit = true;
                    break;
                }
                AudioCommand::SetVolume(v) => {
                    pending_vol = Some(v.clamp(0.0, 1.0));
                }
                AudioCommand::Seek {
                    target_ms,
                    request_id,
                } => {
                    pending_seek = Some((target_ms, request_id));
                }
                AudioCommand::SetPaused(p) => {
                    playing = !p;
                    shared.paused.store(p, Ordering::Release);
                    if current.is_some() {
                        set_state(
                            if p {
                                TransportState::Paused
                            } else {
                                TransportState::Playing
                            },
                            &meta,
                            &evt_tx,
                        );
                    }
                }
                AudioCommand::SetDevice { device_name, mode } => {
                    let was_playing = playing;
                    let resume_ms = shared.position_ms.load(Ordering::Relaxed);
                    shared.paused.store(true, Ordering::Release);
                    generation += 1;
                    shared.active_generation.store(generation, Ordering::Release);

                    // Create a fresh PCM ringbuffer for the new audio output
                    let rb_new = HeapRb::<PcmBlock>::new(96);
                    let (new_prod, new_cons) = rb_new.split();
                    // Note: analysis ring is kept on initial output; for hot-switched output we attach a dummy ring
                    let dummy_rb = HeapRb::<(f32, f32)>::new(1024);
                    let (dummy_prod, _dummy_cons) = dummy_rb.split();

                    let opened = match open_output_with_fallback(
                        device_name.as_deref(),
                        mode,
                        new_cons,
                        dummy_prod,
                        shared.clone(),
                    ) {
                        Ok((out, msg)) => Ok((out, msg)),
                        Err(e) if e.starts_with("EXCLUSIVE_FALLBACK:") => {
                            let reason = e.trim_start_matches("EXCLUSIVE_FALLBACK:").to_string();
                            let rb_fb = HeapRb::<PcmBlock>::new(96);
                            let (fb_prod, fb_cons) = rb_fb.split();
                            let drb = HeapRb::<(f32, f32)>::new(1024);
                            let (dp, _dc) = drb.split();
                            match SharedOutput::open_by_name(
                                device_name.as_deref(),
                                fb_cons,
                                dp,
                                shared.clone(),
                            ) {
                                Ok(sh) => {
                                    prod = fb_prod;
                                    Ok((
                                        ActiveOutput::Shared(sh),
                                        Some(format!("Exclusive недоступен ({reason}) → Shared")),
                                    ))
                                }
                                Err(e2) => Err(e2),
                            }
                        }
                        Err(e) => Err(e),
                    };

                    match opened {
                        Ok((new_out, warn_msg)) => {
                            #[cfg(windows)]
                            let use_new_prod =
                                matches!(new_out, ActiveOutput::Exclusive(_)) || warn_msg.is_none();
                            #[cfg(not(windows))]
                            let use_new_prod = warn_msg.is_none();
                            if use_new_prod {
                                prod = new_prod;
                            }
                            output = new_out;
                            out_info = output.info().clone();
                            if let Ok(mut m) = meta.lock() {
                                m.output_format = Some(out_info.clone());
                            }
                            let _ = evt_tx.send(AudioEvent::DeviceChanged(out_info.clone()));
                            if let Some(w) = warn_msg {
                                let _ = evt_tx.send(AudioEvent::Error {
                                    message: w,
                                    recoverable: true,
                                });
                            }
                            // Re-open current track at new sample rate & resume position
                            if let Some(ref p) = current_playable {
                                if let Ok(mut dec) = TrackDecoder::open(
                                    p,
                                    out_info.sample_rate,
                                    out_info.channels,
                                    Some(icy_tx.clone()),
                                ) {
                                    if resume_ms > 500 && dec.capabilities().seekable {
                                        let _ = dec.seek_ms(resume_ms);
                                    }
                                    current = Some(dec);
                                    playing = was_playing;
                                    shared.paused.store(!was_playing, Ordering::Release);
                                }
                            }
                        }
                        Err(e) => {
                            let _ = evt_tx.send(AudioEvent::Error {
                                message: format!("Ошибка смены устройства: {e}"),
                                recoverable: true,
                            });
                            shared.paused.store(!was_playing, Ordering::Release);
                        }
                    }
                }
                AudioCommand::Stop => {
                    generation += 1;
                    shared.active_generation.store(generation, Ordering::Release);
                    shared.paused.store(true, Ordering::Release);
                    shared.current_track_id.store(0, Ordering::Release);
                    shared.position_ms.store(0, Ordering::Release);
                    current = None;
                    current_playable = None;
                    primed = None;
                    active_track_id = None;
                    playing = false;
                    if let Ok(mut m) = meta.lock() {
                        m.duration_ms = None;
                        m.source_format = None;
                        m.seekable = false;
                    }
                    set_state(TransportState::Stopped, &meta, &evt_tx);
                }
                AudioCommand::PrimeNext { playable, .. } => {
                    primed = None;
                    if let Some(p) = playable
                        && matches!(p.source, crate::core::types::TrackSource::Local(_))
                        && let Ok(dec) = TrackDecoder::open(
                            &p,
                            out_info.sample_rate,
                            out_info.channels,
                            None,
                        )
                    {
                        primed = Some((p, dec));
                    }
                }
                AudioCommand::Open {
                    playable,
                    autoplay,
                    request_id,
                } => {
                    pending_seek = None;
                    generation += 1;
                    shared.active_generation.store(generation, Ordering::Release);
                    shared.paused.store(true, Ordering::Release);
                    primed = None;
                    set_state(TransportState::Buffering, &meta, &evt_tx);

                    match TrackDecoder::open(
                        &playable,
                        out_info.sample_rate,
                        out_info.channels,
                        Some(icy_tx.clone()),
                    ) {
                        Ok(dec) => {
                            let caps = dec.capabilities();
                            let src_fmt = dec.source_format().clone();
                            active_track_id = Some(playable.track_id);
                            current_playable = Some(playable.clone());
                            shared
                                .current_track_id
                                .store(playable.track_id, Ordering::Release);
                            shared.position_ms.store(0, Ordering::Release);
                            if let Ok(mut m) = meta.lock() {
                                m.duration_ms = caps.duration_ms;
                                m.source_format = Some(src_fmt.clone());
                                m.seekable = caps.seekable;
                            }
                            current = Some(dec);

                            for _ in 0..16 {
                                if prod.vacant_len() == 0 {
                                    break;
                                }
                                if let Some(d) = current.as_mut() {
                                    match d.next_block(generation) {
                                        DecodeStep::Block(b) => {
                                            let _ = prod.try_push(b);
                                        }
                                        DecodeStep::Eof => break,
                                        DecodeStep::Error(e) => {
                                            let _ = evt_tx.send(AudioEvent::Error {
                                                message: e,
                                                recoverable: true,
                                            });
                                            break;
                                        }
                                    }
                                }
                            }

                            playing = autoplay;
                            shared.paused.store(!autoplay, Ordering::Release);
                            let _ = evt_tx.send(AudioEvent::Opened {
                                track_id: playable.track_id,
                                capabilities: caps,
                                source_format: src_fmt,
                                generation,
                                request_id,
                            });
                            set_state(
                                if autoplay {
                                    TransportState::Playing
                                } else {
                                    TransportState::Paused
                                },
                                &meta,
                                &evt_tx,
                            );
                        }
                        Err(e) => {
                            current = None;
                            current_playable = None;
                            active_track_id = None;
                            playing = false;
                            set_state(TransportState::Stopped, &meta, &evt_tx);
                            let _ = evt_tx.send(AudioEvent::Error {
                                message: format!("Не удалось открыть поток: {e}"),
                                recoverable: true,
                            });
                        }
                    }
                }
            }
        }

        if should_exit {
            break;
        }

        if let Some(v) = pending_vol {
            shared.set_volume(v);
        }

        if let Some((target_ms, request_id)) = pending_seek
            && let Some(dec) = current.as_mut()
        {
            generation += 1;
            shared.active_generation.store(generation, Ordering::Release);
            match dec.seek_ms(target_ms) {
                Ok(actual_ms) => {
                    shared.position_ms.store(actual_ms, Ordering::Release);
                    let _ = evt_tx.send(AudioEvent::SeekCompleted {
                        request_id,
                        actual_ms,
                    });
                }
                Err(e) => {
                    let _ = evt_tx.send(AudioEvent::Error {
                        message: format!("Ошибка перемотки: {e}"),
                        recoverable: true,
                    });
                }
            }
        }

        let ended_gen = shared.ended_generation.load(Ordering::Acquire);
        if ended_gen == generation && ended_gen != last_reported_ended_gen {
            last_reported_ended_gen = ended_gen;
            if let Some(tid) = active_track_id {
                playing = false;
                shared.paused.store(true, Ordering::Release);
                set_state(TransportState::Stopped, &meta, &evt_tx);
                let _ = evt_tx.send(AudioEvent::Ended {
                    track_id: tid,
                    generation: ended_gen,
                });
            }
        }

        if current.is_some() {
            let mut pushed = 0;
            while prod.vacant_len() > 0 && pushed < 8 {
                let step = match current.as_mut() {
                    Some(d) => d.next_block(generation),
                    None => break,
                };
                match step {
                    DecodeStep::Block(b) => {
                        if prod.try_push(b).is_err() {
                            break;
                        }
                        pushed += 1;
                    }
                    DecodeStep::Eof => {
                        if let Some((next_playable, next_dec)) = primed.take() {
                            let caps = next_dec.capabilities();
                            let src_fmt = next_dec.source_format().clone();
                            active_track_id = Some(next_playable.track_id);
                            current_playable = Some(next_playable.clone());
                            if let Ok(mut m) = meta.lock() {
                                m.duration_ms = caps.duration_ms;
                                m.source_format = Some(src_fmt.clone());
                                m.seekable = caps.seekable;
                            }
                            current = Some(next_dec);
                            let _ = evt_tx.send(AudioEvent::TrackChanged {
                                track_id: next_playable.track_id,
                                source_format: src_fmt,
                                capabilities: caps,
                                generation,
                            });
                        } else {
                            let mut eof_block = PcmBlock::default();
                            eof_block.generation = generation;
                            eof_block.track_id = active_track_id.unwrap_or(0);
                            eof_block.is_track_end = true;
                            let _ = prod.try_push(eof_block);
                            current = None;
                            break;
                        }
                    }
                    DecodeStep::Error(e) => {
                        let _ = evt_tx.send(AudioEvent::Error {
                            message: e,
                            recoverable: true,
                        });
                        current = None;
                        break;
                    }
                }
            }
        }
    }
}
