use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{Wake, bounded};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AudioBufferSourceNode, AudioContext, AudioContextOptions, AudioProcessingEvent, MediaStream,
    MediaStreamAudioSourceNode, MediaStreamConstraints, MediaStreamTrack, ScriptProcessorNode,
};

use super::super::CaptureError;
use super::{
    LiveAudioEvent, LiveAudioHandle, LiveOutputCommand, pcm16_rms, send_event, zero_pcm_base64,
};

fn downsample_f32_to_pcm16(samples: &[f32], src_rate: f32, dst_rate: u32) -> Vec<u8> {
    if samples.is_empty() || src_rate <= 0.0 || dst_rate == 0 {
        return Vec::new();
    }
    let ratio = (src_rate / dst_rate as f32).max(0.1);
    let out_len = ((samples.len() as f32) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len * 2);
    for i in 0..out_len {
        let pos = (i as f32) * ratio;
        let idx = (pos as usize).min(samples.len() - 1);
        let s = samples[idx].clamp(-1.0, 1.0);
        let sample = (s * 32767.0).round() as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

pub(super) fn start(
    input_rate: u32,
    output_rate: u32,
    send_silence_when_muted: bool,
    wake: Wake,
) -> Result<LiveAudioHandle, CaptureError> {
    let window = web_sys::window().ok_or(CaptureError::Unavailable)?;
    if !window.is_secure_context() {
        return Err(CaptureError::Unavailable);
    }
    let devices = window
        .navigator()
        .media_devices()
        .map_err(|_| CaptureError::Unavailable)?;
    let constraints = MediaStreamConstraints::new();
    let audio_opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &audio_opts,
        &JsValue::from_str("echoCancellation"),
        &JsValue::TRUE,
    );
    let _ = js_sys::Reflect::set(
        &audio_opts,
        &JsValue::from_str("channelCount"),
        &JsValue::from_f64(1.0),
    );
    constraints.set_audio(&audio_opts);
    let promise = devices
        .get_user_media_with_constraints(&constraints)
        .map_err(|_| CaptureError::Unavailable)?;

    let opts = AudioContextOptions::new();
    opts.set_sample_rate(output_rate as f32);
    let ctx = AudioContext::new_with_context_options(&opts)
        .or_else(|_| AudioContext::new())
        .map_err(|_| CaptureError::Unavailable)?;

    let (event_tx, event_rx) = bounded(128);
    let (output_tx, output_rx) = bounded::<LiveOutputCommand>(128);
    let muted = Arc::new(AtomicBool::new(false));
    let closed = Rc::new(RefCell::new(false));
    let input_level = Arc::new(AtomicU32::new(0));
    let output_level = Arc::new(AtomicU32::new(0));
    let played_bytes = Arc::new(AtomicU64::new(0));
    let flush_generation = Arc::new(AtomicU64::new(0));

    struct ScheduledSource {
        id: u64,
        node: AudioBufferSourceNode,
        start_time: f64,
        end_time: f64,
        byte_len: u64,
        _onended: Closure<dyn FnMut(web_sys::Event)>,
    }

    struct WebLiveState {
        ctx: Option<AudioContext>,
        stream: Option<MediaStream>,
        source: Option<MediaStreamAudioSourceNode>,
        processor: Option<ScriptProcessorNode>,
        _onprocess: Option<Closure<dyn FnMut(AudioProcessingEvent)>>,
        active_sources: Vec<ScheduledSource>,
        next_source_id: u64,
        next_start_time: f64,
    }

    impl WebLiveState {
        #[allow(deprecated)]
        fn flush_sources(&mut self, played_bytes: &AtomicU64) -> bool {
            let had_active = !self.active_sources.is_empty();
            let now = self.ctx.as_ref().map(|c| c.current_time()).unwrap_or(0.0);
            let mut partial_played: u64 = 0;
            for entry in self.active_sources.drain(..) {
                let dur = (entry.end_time - entry.start_time).max(1e-6);
                let frac = ((now - entry.start_time) / dur).clamp(0.0, 1.0);
                partial_played =
                    partial_played.saturating_add(((entry.byte_len as f64) * frac).floor() as u64);
                entry.node.set_onended(None);
                let _ = entry.node.stop();
                let _ = entry.node.disconnect();
            }
            if partial_played > 0 {
                played_bytes.fetch_add(partial_played, Ordering::AcqRel);
            }
            self.next_start_time = 0.0;
            had_active
        }

        fn cleanup(&mut self, played_bytes: &AtomicU64) {
            let _ = self.flush_sources(played_bytes);
            if let Some(p) = self.processor.take() {
                p.set_onaudioprocess(None);
                let _ = p.disconnect();
            }
            if let Some(s) = self.source.take() {
                let _ = s.disconnect();
            }
            if let Some(stream) = self.stream.take() {
                let tracks = stream.get_tracks();
                for i in 0..tracks.length() {
                    if let Ok(track) = tracks.get(i).dyn_into::<MediaStreamTrack>() {
                        track.stop();
                    }
                }
            }
            if let Some(ctx) = self.ctx.take() {
                let _ = ctx.close();
            }
            self._onprocess = None;
        }
    }

    let state = Rc::new(RefCell::new(WebLiveState {
        ctx: Some(ctx.clone()),
        stream: None,
        source: None,
        processor: None,
        _onprocess: None,
        active_sources: Vec::new(),
        next_source_id: 0,
        next_start_time: 0.0,
    }));

    let mic_state = state.clone();
    let mic_closed = closed.clone();
    let mic_muted = muted.clone();
    let mic_level = input_level.clone();
    let mic_tx = event_tx.clone();
    let mic_wake = wake.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let stream_val = match JsFuture::from(promise).await {
            Ok(v) => v,
            Err(_) => {
                send_event(
                    &mic_tx,
                    LiveAudioEvent::Error(CaptureError::PermissionDenied),
                );
                mic_wake();
                return;
            }
        };
        let Ok(stream) = stream_val.dyn_into::<MediaStream>() else {
            send_event(&mic_tx, LiveAudioEvent::Error(CaptureError::Failed));
            mic_wake();
            return;
        };
        if *mic_closed.borrow() {
            let tracks = stream.get_tracks();
            for i in 0..tracks.length() {
                if let Ok(track) = tracks.get(i).dyn_into::<MediaStreamTrack>() {
                    track.stop();
                }
            }
            return;
        }
        let Ok(source) = ctx.create_media_stream_source(&stream) else {
            send_event(&mic_tx, LiveAudioEvent::Error(CaptureError::Failed));
            mic_wake();
            return;
        };
        #[allow(deprecated)]
        let Ok(processor) = ctx.create_script_processor_with_buffer_size_and_number_of_input_channels_and_number_of_output_channels(2048, 1, 1) else {
            send_event(&mic_tx, LiveAudioEvent::Error(CaptureError::Failed));
            mic_wake();
            return;
        };
        let src_rate = ctx.sample_rate();
        let proc_closed = mic_closed.clone();
        let proc_muted = mic_muted.clone();
        let proc_level = mic_level.clone();
        let proc_tx = mic_tx.clone();
        let proc_wake = mic_wake.clone();
        let onprocess = Closure::wrap(Box::new(move |ev: AudioProcessingEvent| {
            if *proc_closed.borrow() {
                return;
            }
            let Ok(buf) = ev.input_buffer() else { return };
            let Ok(channel) = buf.get_channel_data(0) else {
                return;
            };
            if proc_muted.load(Ordering::Acquire) {
                proc_level.store(0.0f32.to_bits(), Ordering::Relaxed);
                if send_silence_when_muted {
                    let out_len = ((channel.len() as f32) / (src_rate / input_rate as f32).max(0.1))
                        .floor() as usize;
                    if out_len > 0 {
                        let _ = proc_tx.try_send(LiveAudioEvent::InputPcm {
                            pcm_base64: zero_pcm_base64(out_len * 2),
                            rms: 0.0,
                        });
                        proc_wake();
                    }
                }
                return;
            }
            let pcm = downsample_f32_to_pcm16(&channel, src_rate, input_rate);
            if pcm.is_empty() {
                return;
            }
            let rms = pcm16_rms(&pcm);
            proc_level.store(rms.to_bits(), Ordering::Relaxed);
            let _ = proc_tx.try_send(LiveAudioEvent::InputPcm {
                pcm_base64: STANDARD.encode(&pcm),
                rms,
            });
            proc_wake();
        }) as Box<dyn FnMut(AudioProcessingEvent)>);
        processor.set_onaudioprocess(Some(onprocess.as_ref().unchecked_ref()));
        let _ = source.connect_with_audio_node(&processor);
        if let Ok(gain) = ctx.create_gain() {
            gain.gain().set_value(0.0);
            let _ = processor.connect_with_audio_node(&gain);
            let _ = gain.connect_with_audio_node(&ctx.destination());
        }
        let mut st = mic_state.borrow_mut();
        st.stream = Some(stream);
        st.source = Some(source);
        st.processor = Some(processor);
        st._onprocess = Some(onprocess);
    });

    let out_state = state.clone();
    let out_closed = closed.clone();
    let out_tx = event_tx.clone();
    let out_wake = wake.clone();
    let out_played = played_bytes.clone();
    let out_level = output_level.clone();
    let out_gen = flush_generation.clone();
    wasm_bindgen_futures::spawn_local(async move {
        while let Ok(cmd) = output_rx.recv().await {
            if *out_closed.borrow() {
                break;
            }
            match cmd {
                LiveOutputCommand::Chunk { generation, bytes } => {
                    if generation != out_gen.load(Ordering::Acquire) {
                        continue;
                    }
                    let samples = bytes.len() / 2;
                    if samples == 0 {
                        continue;
                    }
                    let mut st = out_state.borrow_mut();
                    let Some(ctx) = st.ctx.clone() else { break };
                    let _ = ctx.resume();
                    let Ok(buf) = ctx.create_buffer(1, samples as u32, output_rate as f32) else {
                        continue;
                    };
                    let floats: Vec<f32> = bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|p| i16::from_le_bytes([p[0], p[1]]) as f32 / 32768.0)
                        .collect();
                    if buf.copy_to_channel(&floats, 0).is_err() {
                        continue;
                    }
                    let Ok(node) = ctx.create_buffer_source() else {
                        continue;
                    };
                    node.set_buffer(Some(&buf));
                    let _ = node.connect_with_audio_node(&ctx.destination());
                    let now = ctx.current_time();
                    let start_at = st.next_start_time.max(now + 0.01);
                    let duration = samples as f64 / f64::from(output_rate);
                    let end_at = start_at + duration;
                    st.next_start_time = end_at;
                    st.next_source_id = st.next_source_id.wrapping_add(1);
                    let source_id = st.next_source_id;
                    let byte_len = (samples * 2) as u64;

                    let ended_state = out_state.clone();
                    let ended_closed = out_closed.clone();
                    let ended_tx = out_tx.clone();
                    let ended_wake = out_wake.clone();
                    let ended_played = out_played.clone();
                    let ended_level = out_level.clone();
                    let onended = Closure::wrap(Box::new(move |_ev: web_sys::Event| {
                        if *ended_closed.borrow() {
                            return;
                        }
                        let became_empty = {
                            let Ok(mut st) = ended_state.try_borrow_mut() else {
                                return;
                            };
                            if let Some(pos) =
                                st.active_sources.iter().position(|s| s.id == source_id)
                            {
                                let entry = st.active_sources.remove(pos);
                                let _ = entry.node.disconnect();
                                ended_played.fetch_add(entry.byte_len, Ordering::AcqRel);
                                st.active_sources.is_empty()
                            } else {
                                false
                            }
                        };
                        if became_empty {
                            ended_level.store(0.0f32.to_bits(), Ordering::Relaxed);
                            let _ = ended_tx.try_send(LiveAudioEvent::PlaybackChanged(false));
                            ended_wake();
                        }
                    })
                        as Box<dyn FnMut(web_sys::Event)>);
                    #[allow(deprecated)]
                    node.set_onended(Some(onended.as_ref().unchecked_ref()));

                    let was_empty = st.active_sources.is_empty();
                    let _ = node.start_with_when(start_at);
                    st.active_sources.push(ScheduledSource {
                        id: source_id,
                        node,
                        start_time: start_at,
                        end_time: end_at,
                        byte_len,
                        _onended: onended,
                    });
                    if was_empty {
                        let _ = out_tx.try_send(LiveAudioEvent::PlaybackChanged(true));
                        out_wake();
                    }
                }
                LiveOutputCommand::Flush => {
                    if out_state.borrow_mut().flush_sources(&out_played) {
                        let _ = out_tx.try_send(LiveAudioEvent::PlaybackChanged(false));
                        out_wake();
                    }
                }
                LiveOutputCommand::Close => break,
            }
        }
        out_state.borrow_mut().cleanup(&out_played);
    });

    let flush_state = state.clone();
    let flush_played = played_bytes.clone();
    let flush_tx = event_tx;
    let flush_wake = wake;
    let close_played = played_bytes.clone();
    Ok(LiveAudioHandle {
        events: event_rx,
        muted,
        input_level,
        output_level,
        played_bytes,
        flush_generation,
        output_tx,
        flush_hook: Some(Box::new(move || {
            if let Ok(mut st) = flush_state.try_borrow_mut() {
                if st.flush_sources(&flush_played) {
                    let _ = flush_tx.try_send(LiveAudioEvent::PlaybackChanged(false));
                    flush_wake();
                }
            }
        })),
        close_fn: Some(Box::new(move || {
            *closed.borrow_mut() = true;
            state.borrow_mut().cleanup(&close_played);
        })),
    })
}
