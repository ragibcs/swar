use crate::sys::{TimedWorkerStdin, bind_secure_socket, load_config, save_config, verify_peer_uid};
use crate::worker::{WorkerControl, WorkerReply, recv_reply, send_control, send_pcm};
use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::{BufReader, BufWriter, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use swar_core::protocol::{read_frame, write_frame};
use swar_core::transcript::apply_bangla_digits;
use swar_core::{
    ClientRequest, Config, DaemonEvent, DaemonResponse, DaemonStatus, Language, OutputMode,
    SessionId, SessionState, StateMachine, SwarError, SwarPaths, TransitionOutcome,
};
use swar_engine::{AudioResampler, CaptureSession, ModelStore};
use swar_platform::{DeliveryOutcome, DeliveryPlan, HyprlandPlatform, Platform, deliver_text};

const MAX_WORKER_RESTARTS_PER_MIN: usize = 3;
const LEVEL_THROTTLE_MS: u64 = 100; // <= 10 updates/sec per plan
const MAX_PREBUFFER_SAMPLES: usize = 16_000 * 10;
const STOP_TIMEOUT: Duration = Duration::from_secs(20);
static NEXT_WORKER_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct AudioPrebuffer {
    chunks: Vec<Vec<f32>>,
    samples: usize,
}

#[derive(Default)]
struct LiveInsert {
    inserted: String,
    blocked: bool,
}

impl LiveInsert {
    fn clear(&mut self) {
        self.inserted.clear();
        self.blocked = false;
    }

    fn delta<'a>(&self, committed: &'a str) -> Option<&'a str> {
        if self.blocked {
            return None;
        }
        committed.strip_prefix(&self.inserted)
    }
}

impl AudioPrebuffer {
    fn push(&mut self, chunk: Vec<f32>) -> bool {
        if chunk.len() > MAX_PREBUFFER_SAMPLES.saturating_sub(self.samples) {
            return false;
        }
        self.samples += chunk.len();
        self.chunks.push(chunk);
        true
    }

    fn take(&mut self) -> Vec<Vec<f32>> {
        self.samples = 0;
        std::mem::take(&mut self.chunks)
    }

    fn clear(&mut self) {
        self.samples = 0;
        self.chunks.clear();
    }
}

enum InternalMsg {
    Client {
        req: ClientRequest,
        reply: mpsc::Sender<DaemonResponse>,
    },
    NewSubscriber(UnixStream),
    WorkerReply {
        worker_id: u64,
        reply: WorkerReply,
    },
    WorkerExited {
        worker_id: u64,
    },
    AudioChunk {
        session_id: SessionId,
        pcm_16k: Vec<f32>,
    },
    AudioLevel {
        session_id: SessionId,
        rms: f32,
    },
    AudioOverflow {
        session_id: SessionId,
    },
    AudioDisconnected {
        session_id: SessionId,
    },
    AudioDrained {
        session_id: SessionId,
    },
    Tick,
}

struct WorkerProcess {
    id: u64,
    child: Child,
    stdin: BufWriter<TimedWorkerStdin>,
    loaded_language: Option<Language>,
}

struct ActiveCapture {
    _session: CaptureSession,
    stop_flag: Arc<AtomicBool>,
}

pub fn run_daemon(paths: SwarPaths) -> Result<(), SwarError> {
    run_daemon_with_platform(paths, Arc::new(HyprlandPlatform::new()), true)
}

pub fn run_daemon_with_platform(
    paths: SwarPaths,
    platform: Arc<dyn Platform>,
    spawn_ui_on_start: bool,
) -> Result<(), SwarError> {
    let listener = bind_secure_socket(&paths.socket_path())?;
    let (tx, rx) = mpsc::channel::<InternalMsg>();

    // Socket accept thread
    let tx_accept = tx.clone();
    thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else {
                continue;
            };
            if verify_peer_uid(&stream).is_err() {
                continue;
            }
            let tx_conn = tx_accept.clone();
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let Ok(req) = read_frame::<_, ClientRequest>(&mut stream) else {
                    return;
                };
                if matches!(req, ClientRequest::Subscribe) {
                    let _ = stream.set_read_timeout(None);
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    if write_frame(&mut stream, &DaemonResponse::Subscribed).is_ok() {
                        let _ = tx_conn.send(InternalMsg::NewSubscriber(stream));
                    }
                    return;
                }
                let (rtx, rrx) = mpsc::channel();
                if tx_conn
                    .send(InternalMsg::Client { req, reply: rtx })
                    .is_ok()
                    && let Ok(resp) = rrx.recv_timeout(Duration::from_secs(15))
                {
                    let _ = write_frame(&mut stream, &resp);
                }
            });
        }
    });

    // Low-frequency housekeeping timer (1s only while worker is loaded or recording; zero wakeups when completely idle would be ideal,
    // so we sleep 5s when worker is unloaded and idle).
    let tx_tick = tx.clone();
    let tick_shutdown = Arc::new(AtomicBool::new(false));
    let tick_flag = Arc::clone(&tick_shutdown);
    thread::spawn(move || {
        while !tick_flag.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_secs(2));
            if tx_tick.send(InternalMsg::Tick).is_err() {
                break;
            }
        }
    });

    let mut cfg = load_config(&paths);
    let mut sm = StateMachine::new(cfg.default_language);
    let mut worker: Option<WorkerProcess> = None;
    let mut capture: Option<ActiveCapture> = None;
    let mut subscribers: Vec<UnixStream> = Vec::new();
    let mut prebuffer = AudioPrebuffer::default();
    let mut session_started_at: Option<Instant> = None;
    let mut last_activity = Instant::now();
    let mut last_level_sent = Instant::now();
    let mut last_rms_sent: f32 = -1.0;
    let mut worker_restarts: VecDeque<Instant> = VecDeque::new();
    let mut pending_review_text: Option<(SessionId, String, Option<String>)> = None;
    let mut pending_stop_before_ready = false;
    let mut audio_drained = false;
    let mut live_insert = LiveInsert::default();
    let mut stop_wait_since: Option<Instant> = None;

    tracing::info!("swar daemon listening");

    while let Ok(msg) = rx.recv() {
        match msg {
            InternalMsg::NewSubscriber(mut stream) => {
                let snap = sm.snapshot();
                let elapsed = session_started_at.map_or(0, |t| t.elapsed().as_millis() as u64);
                let _ = write_frame(
                    &mut stream,
                    &DaemonEvent::StateChanged {
                        session_id: snap.session_id.0,
                        state: snap.state,
                        language: snap.language,
                        elapsed_ms: elapsed,
                    },
                );
                if !snap.committed_text.is_empty() || !snap.unfinished_text.is_empty() {
                    let _ = write_frame(
                        &mut stream,
                        &DaemonEvent::TranscriptUpdated {
                            session_id: snap.session_id.0,
                            committed: snap.committed_text,
                            unfinished: snap.unfinished_text,
                            incomplete: snap.incomplete,
                        },
                    );
                }
                subscribers.push(stream);
            }

            InternalMsg::Client { req, reply } => {
                last_activity = Instant::now();
                let resp = match req {
                    ClientRequest::Status => {
                        let snap = sm.snapshot();
                        DaemonResponse::Status(DaemonStatus {
                            state: snap.state,
                            session_id: snap.session_id.0,
                            language: snap.language,
                            worker_running: worker.is_some(),
                            loaded_language: worker.as_ref().and_then(|w| w.loaded_language),
                            offline_mode: cfg.offline_mode,
                            elapsed_ms: session_started_at
                                .map_or(0, |t| t.elapsed().as_millis() as u64),
                        })
                    }
                    ClientRequest::GetConfig => DaemonResponse::Config(cfg.clone()),
                    ClientRequest::UpdateConfig { mut config } => {
                        config.sanitize();
                        match save_config(&paths, &config) {
                            Ok(()) => {
                                cfg = config;
                                DaemonResponse::Ok { message: None }
                            }
                            Err(e) => error_resp(&e),
                        }
                    }
                    ClientRequest::ListModels => {
                        let store = ModelStore::pinned(paths.models_dir());
                        DaemonResponse::Models {
                            models: store.list_status(),
                        }
                    }
                    ClientRequest::InstallModel { language } => {
                        let store = ModelStore::pinned(paths.models_dir());
                        if cfg.offline_mode {
                            error_resp(&SwarError::OfflineModeBlocked)
                        } else {
                            let offline = cfg.offline_mode;
                            let sub_tx = tx.clone();
                            // Run install on a background thread so daemon stays responsive.
                            thread::spawn(move || {
                                let _ = store.install(language, offline, |_prog| {
                                    let _ = sub_tx.send(InternalMsg::Tick);
                                });
                            });
                            DaemonResponse::Ok {
                                message: Some("model installation started".into()),
                            }
                        }
                    }
                    ClientRequest::RemoveModel { language } => {
                        let store = ModelStore::pinned(paths.models_dir());
                        match store.remove_language(language) {
                            Ok(()) => DaemonResponse::Ok { message: None },
                            Err(e) => error_resp(&e),
                        }
                    }
                    ClientRequest::Start { language } => start_session_flow(
                        language.unwrap_or(cfg.default_language),
                        &paths,
                        &cfg,
                        &platform,
                        &mut sm,
                        &mut worker,
                        &mut capture,
                        &mut prebuffer,
                        &mut session_started_at,
                        &mut pending_stop_before_ready,
                        &mut audio_drained,
                        &mut live_insert,
                        &mut worker_restarts,
                        &mut subscribers,
                        &tx,
                        spawn_ui_on_start,
                    ),
                    ClientRequest::Stop => stop_session_flow(
                        &mut sm,
                        &mut worker,
                        &mut capture,
                        &mut pending_stop_before_ready,
                        session_started_at,
                        &mut subscribers,
                    ),
                    ClientRequest::Toggle { language } => {
                        if sm.state() == SessionState::Idle {
                            start_session_flow(
                                language.unwrap_or(cfg.default_language),
                                &paths,
                                &cfg,
                                &platform,
                                &mut sm,
                                &mut worker,
                                &mut capture,
                                &mut prebuffer,
                                &mut session_started_at,
                                &mut pending_stop_before_ready,
                                &mut audio_drained,
                                &mut live_insert,
                                &mut worker_restarts,
                                &mut subscribers,
                                &tx,
                                spawn_ui_on_start,
                            )
                        } else if matches!(
                            sm.state(),
                            SessionState::Preparing | SessionState::Recording
                        ) {
                            stop_session_flow(
                                &mut sm,
                                &mut worker,
                                &mut capture,
                                &mut pending_stop_before_ready,
                                session_started_at,
                                &mut subscribers,
                            )
                        } else {
                            DaemonResponse::Ok { message: None }
                        }
                    }
                    ClientRequest::Cancel => {
                        stop_capture(&mut capture);
                        prebuffer.clear();
                        pending_stop_before_ready = false;
                        audio_drained = false;
                        live_insert.clear();
                        pending_review_text = None;
                        if let Some(sid) = sm.cancel() {
                            if let Some(w) = worker.as_mut() {
                                let _ = send_control(
                                    &mut w.stdin,
                                    &WorkerControl::CancelSession { session_id: sid.0 },
                                );
                            }
                            broadcast_state(&mut subscribers, &sm, session_started_at);
                        }
                        session_started_at = None;
                        DaemonResponse::Ok { message: None }
                    }
                    ClientRequest::SetLanguage { language } => {
                        // TinyASR uses one language per session: switching language starts a fresh session.
                        if !may_switch_language(&sm) {
                            error_resp(&SwarError::Config(
                                "Stop the current dictation before switching language so recognized words are kept".into(),
                            ))
                        } else {
                            cfg.default_language = language;
                            let _ = save_config(&paths, &cfg);
                            if sm.state().is_active() {
                                stop_capture(&mut capture);
                                prebuffer.clear();
                                if let Some(sid) = sm.cancel()
                                    && let Some(w) = worker.as_mut()
                                {
                                    let _ = send_control(
                                        &mut w.stdin,
                                        &WorkerControl::CancelSession { session_id: sid.0 },
                                    );
                                }
                                start_session_flow(
                                    language,
                                    &paths,
                                    &cfg,
                                    &platform,
                                    &mut sm,
                                    &mut worker,
                                    &mut capture,
                                    &mut prebuffer,
                                    &mut session_started_at,
                                    &mut pending_stop_before_ready,
                                    &mut audio_drained,
                                    &mut live_insert,
                                    &mut worker_restarts,
                                    &mut subscribers,
                                    &tx,
                                    spawn_ui_on_start,
                                )
                            } else {
                                DaemonResponse::Ok { message: None }
                            }
                        }
                    }
                    ClientRequest::Deliver {
                        session_id,
                        text,
                        mode,
                    } => {
                        let target_win = if mode == OutputMode::Copy {
                            // Error recovery also uses Copy; it never sends a paste chord.
                            take_review(&mut pending_review_text, session_id)
                                .and_then(|(_, _, target)| target)
                        } else {
                            let Some((_, _, target)) =
                                take_review(&mut pending_review_text, session_id)
                            else {
                                let _ = reply.send(DaemonResponse::Error {
                                    code: "invalid_session".into(),
                                    message: "No review is pending for this session".into(),
                                });
                                continue;
                            };
                            target
                        };

                        let plan = DeliveryPlan {
                            mode,
                            target_window_address: target_win.clone(),
                            terminal_paste_opt_in: cfg.terminal_paste_opt_in,
                        };
                        let outcome = deliver_text(platform.as_ref(), &text, &plan);
                        if matches!(outcome, DeliveryOutcome::NeedsReview { .. }) {
                            pending_review_text =
                                Some((SessionId(session_id), text.clone(), target_win));
                        }
                        if sm.active_session_id() == Some(SessionId(session_id))
                            && sm.state() == SessionState::Ready
                        {
                            let _ = sm.begin_delivery(SessionId(session_id));
                            sm.complete_delivery(SessionId(session_id));
                        }
                        emit_delivery_outcome(&mut subscribers, session_id, &text, false, outcome);
                        broadcast_state(&mut subscribers, &sm, session_started_at);
                        session_started_at = None;
                        DaemonResponse::Ok { message: None }
                    }
                    ClientRequest::Discard { session_id } => {
                        if take_review(&mut pending_review_text, session_id).is_none() {
                            let _ = reply.send(DaemonResponse::Error {
                                code: "invalid_session".into(),
                                message: "No review is pending for this session".into(),
                            });
                            continue;
                        }
                        if sm.active_session_id() == Some(SessionId(session_id)) {
                            sm.cancel();
                            broadcast_state(&mut subscribers, &sm, session_started_at);
                        }
                        session_started_at = None;
                        DaemonResponse::Ok { message: None }
                    }
                    ClientRequest::Shutdown => {
                        let _ = reply.send(DaemonResponse::Ok {
                            message: Some("shutting down".into()),
                        });
                        break;
                    }
                    ClientRequest::Subscribe => DaemonResponse::Subscribed,
                };
                let _ = reply.send(resp);
            }

            InternalMsg::AudioChunk {
                session_id,
                pcm_16k,
            } => {
                if sm.active_session_id() != Some(session_id) {
                    continue;
                }
                match sm.state() {
                    SessionState::Preparing => {
                        // Buffer captured audio while the worker finishes loading the model so the first word is never lost.
                        if !prebuffer.push(pcm_16k) {
                            let _ = sm.mark_audio_overflow(session_id);
                        }
                    }
                    SessionState::Recording => {
                        if let Some(w) = worker.as_mut()
                            && send_pcm(&mut w.stdin, session_id.0, &pcm_16k).is_err()
                        {
                            handle_worker_crash(
                                &mut sm,
                                &mut worker,
                                &mut capture,
                                &mut prebuffer,
                                &mut subscribers,
                            );
                        }
                    }
                    _ => {}
                }
            }

            InternalMsg::AudioLevel { session_id, rms } => {
                if sm.active_session_id() != Some(session_id)
                    || !matches!(
                        sm.state(),
                        SessionState::Preparing | SessionState::Recording
                    )
                {
                    continue;
                }
                let now = Instant::now();
                let changed = (rms - last_rms_sent).abs() > 0.008;
                if changed
                    && now.duration_since(last_level_sent)
                        >= Duration::from_millis(LEVEL_THROTTLE_MS)
                {
                    last_level_sent = now;
                    last_rms_sent = rms;
                    let elapsed_ms =
                        session_started_at.map_or(0, |t| t.elapsed().as_millis() as u64);
                    broadcast(
                        &mut subscribers,
                        &DaemonEvent::AudioLevel {
                            session_id: session_id.0,
                            rms,
                            elapsed_ms,
                        },
                    );
                }
            }

            InternalMsg::AudioOverflow { session_id } => {
                if sm.mark_audio_overflow(session_id) == TransitionOutcome::Accepted {
                    tracing::warn!(session_id = session_id.0, "audio ring buffer overflowed");
                }
            }

            InternalMsg::AudioDisconnected { session_id } => {
                if sm.active_session_id() == Some(session_id) {
                    stop_capture(&mut capture);
                    prebuffer.clear();
                    let recovered = sm.fail_session(session_id);
                    live_insert.clear();
                    broadcast(
                        &mut subscribers,
                        &DaemonEvent::Error {
                            session_id: Some(session_id.0),
                            code: SwarError::MicDisconnected.code().into(),
                            message: "Microphone disconnected".into(),
                            recoverable_text: recovered,
                        },
                    );
                    broadcast_state(&mut subscribers, &sm, session_started_at);
                    session_started_at = None;
                }
            }

            InternalMsg::AudioDrained { session_id } => {
                if sm.active_session_id() == Some(session_id) {
                    audio_drained = true;
                    if pending_stop_before_ready && sm.state() == SessionState::Recording {
                        finish_drained_session(
                            &mut sm,
                            &mut worker,
                            &mut pending_stop_before_ready,
                            session_started_at,
                            &mut subscribers,
                        );
                    }
                }
            }

            InternalMsg::WorkerReply {
                worker_id,
                reply: wreply,
            } => {
                if !worker_event_matches(worker.as_ref().map(|w| w.id), worker_id) {
                    continue;
                }
                last_activity = Instant::now();
                match wreply {
                    WorkerReply::SessionReady {
                        session_id,
                        language,
                        load_ms,
                    } => {
                        let sid = SessionId(session_id);
                        if let Some(w) = worker.as_mut() {
                            w.loaded_language = Some(language);
                        }
                        tracing::info!(
                            session_id,
                            load_ms,
                            lang = language.code(),
                            "worker session ready"
                        );
                        if sm.mark_recording(sid) == TransitionOutcome::Accepted {
                            // Flush all prebuffered PCM captured while model was loading!
                            let queued = prebuffer.take();
                            let write_failed = if let Some(w) = worker.as_mut() {
                                queued
                                    .iter()
                                    .any(|chunk| send_pcm(&mut w.stdin, session_id, chunk).is_err())
                            } else {
                                false
                            };
                            if write_failed {
                                handle_worker_crash(
                                    &mut sm,
                                    &mut worker,
                                    &mut capture,
                                    &mut prebuffer,
                                    &mut subscribers,
                                );
                                live_insert.clear();
                                session_started_at = None;
                                continue;
                            }
                            if pending_stop_before_ready && audio_drained {
                                finish_drained_session(
                                    &mut sm,
                                    &mut worker,
                                    &mut pending_stop_before_ready,
                                    session_started_at,
                                    &mut subscribers,
                                );
                            }
                            broadcast_state(&mut subscribers, &sm, session_started_at);
                        }
                    }
                    WorkerReply::Events { session_id, events } => {
                        let sid = SessionId(session_id);
                        let mut updated = false;
                        for ev in events {
                            if sm.apply_asr_event(sid, ev) == TransitionOutcome::Accepted {
                                updated = true;
                            }
                        }
                        if updated {
                            let snap = sm.snapshot();
                            if cfg.output_mode == OutputMode::Insert
                                && snap.state == SessionState::Recording
                                && !snap.incomplete
                            {
                                let committed =
                                    if snap.language == Language::Bn && cfg.bangla_digits {
                                        apply_bangla_digits(&snap.committed_text)
                                    } else {
                                        snap.committed_text.clone()
                                    };
                                live_insert_step(
                                    platform.as_ref(),
                                    &mut live_insert,
                                    &committed,
                                    snap.target_window.as_deref(),
                                    cfg.terminal_paste_opt_in,
                                );
                            }
                            broadcast(
                                &mut subscribers,
                                &DaemonEvent::TranscriptUpdated {
                                    session_id,
                                    committed: snap.committed_text,
                                    unfinished: snap.unfinished_text,
                                    incomplete: snap.incomplete,
                                },
                            );
                        }
                    }
                    WorkerReply::SessionFinished { session_id } => {
                        let sid = SessionId(session_id);
                        let target_win = sm.target_window().map(ToString::to_string);
                        let lang = sm.language();
                        match sm.finish_finalizing(sid) {
                            TransitionOutcome::NoSpeech => {
                                live_insert.clear();
                                broadcast(
                                    &mut subscribers,
                                    &DaemonEvent::Error {
                                        session_id: Some(session_id),
                                        code: SwarError::NoSpeech.code().into(),
                                        message: "No speech detected".into(),
                                        recoverable_text: None,
                                    },
                                );
                                broadcast_state(&mut subscribers, &sm, session_started_at);
                                session_started_at = None;
                            }
                            TransitionOutcome::ReadyForDelivery { text, incomplete } => {
                                let formatted = if lang == Language::Bn && cfg.bangla_digits {
                                    apply_bangla_digits(&text)
                                } else {
                                    text
                                };
                                if cfg.history_enabled {
                                    let _ = append_history(&paths, lang, &formatted);
                                }
                                let live_partial_inserted = !live_insert.inserted.is_empty();
                                let live_blocked = live_insert.blocked
                                    || (live_partial_inserted
                                        && live_insert.delta(&formatted).is_none());
                                let mode = if incomplete
                                    || live_blocked
                                    || (live_partial_inserted
                                        && cfg.output_mode != OutputMode::Insert)
                                {
                                    OutputMode::Review
                                } else {
                                    cfg.output_mode
                                };
                                let plan = DeliveryPlan {
                                    mode,
                                    target_window_address: target_win.clone(),
                                    terminal_paste_opt_in: cfg.terminal_paste_opt_in,
                                };
                                let _ = sm.begin_delivery(sid);
                                let outcome = if live_partial_inserted {
                                    if mode == OutputMode::Review {
                                        DeliveryOutcome::NeedsReview {
                                            reason: "Part of the text is already in your app. Check it and copy the final text if needed.".into(),
                                        }
                                    } else {
                                        let delta =
                                            live_insert.delta(&formatted).unwrap_or_default();
                                        if delta.is_empty() {
                                            DeliveryOutcome::Inserted {
                                                chord: swar_platform::PasteChord::CtrlV,
                                            }
                                        } else {
                                            let delta_plan = DeliveryPlan {
                                                mode,
                                                target_window_address: target_win.clone(),
                                                terminal_paste_opt_in: cfg.terminal_paste_opt_in,
                                            };
                                            match deliver_text(platform.as_ref(), delta, &delta_plan) {
                                                outcome @ DeliveryOutcome::Inserted { .. } => outcome,
                                                _ => DeliveryOutcome::NeedsReview {
                                                    reason: "Part of the text is already in your app. Check it and copy the final text if needed.".into(),
                                                },
                                            }
                                        }
                                    }
                                } else {
                                    deliver_text(platform.as_ref(), &formatted, &plan)
                                };
                                if live_partial_inserted
                                    && matches!(outcome, DeliveryOutcome::Inserted { .. })
                                {
                                    // Keep the complete final transcript available for recovery
                                    // even though live pastes only copied individual deltas.
                                    let _ = platform.copy_to_clipboard(&formatted);
                                }
                                match outcome {
                                    DeliveryOutcome::NeedsReview { ref reason } => {
                                        pending_review_text =
                                            Some((sid, formatted.clone(), target_win));
                                        // Return state to Idle after handing off to Review window
                                        sm.complete_delivery(sid);
                                        broadcast(
                                            &mut subscribers,
                                            &DaemonEvent::NeedsReview {
                                                session_id,
                                                text: formatted,
                                                reason: reason.clone(),
                                                incomplete,
                                                already_inserted: live_partial_inserted,
                                            },
                                        );
                                    }
                                    other => {
                                        sm.complete_delivery(sid);
                                        emit_delivery_outcome(
                                            &mut subscribers,
                                            session_id,
                                            &formatted,
                                            incomplete,
                                            other,
                                        );
                                    }
                                }
                                live_insert.clear();
                                broadcast_state(&mut subscribers, &sm, session_started_at);
                                session_started_at = None;
                            }
                            _ => {}
                        }
                    }
                    WorkerReply::Error {
                        session_id,
                        message,
                    } => {
                        if !worker_error_is_current(sm.active_session_id(), session_id) {
                            continue;
                        }
                        tracing::error!(session_id, "worker reported error");
                        stop_capture(&mut capture);
                        prebuffer.clear();
                        let recovered = session_id
                            .map(SessionId)
                            .and_then(|sid| sm.fail_session(sid));
                        live_insert.clear();
                        broadcast(
                            &mut subscribers,
                            &DaemonEvent::Error {
                                session_id,
                                code: "worker_failed".into(),
                                message,
                                recoverable_text: recovered,
                            },
                        );
                        broadcast_state(&mut subscribers, &sm, session_started_at);
                        session_started_at = None;
                    }
                }
            }

            InternalMsg::WorkerExited { worker_id } => {
                if !worker_event_matches(worker.as_ref().map(|w| w.id), worker_id) {
                    continue;
                }
                handle_worker_crash(
                    &mut sm,
                    &mut worker,
                    &mut capture,
                    &mut prebuffer,
                    &mut subscribers,
                );
                live_insert.clear();
                session_started_at = None;
            }

            InternalMsg::Tick => {
                // A missing worker reply or audio-drain event must not leave the
                // overlay in "Finishing…" forever. Never paste after this error.
                if processing_timed_out(
                    pending_stop_before_ready || sm.state() == SessionState::Finalizing,
                    &mut stop_wait_since,
                    Instant::now(),
                ) {
                    handle_worker_crash(
                        &mut sm,
                        &mut worker,
                        &mut capture,
                        &mut prebuffer,
                        &mut subscribers,
                    );
                    live_insert.clear();
                    pending_stop_before_ready = false;
                    audio_drained = false;
                    session_started_at = None;
                }
                // Idle unload: terminate worker after `unload_idle_secs` so OS reclaims all model RAM.
                if sm.state() == SessionState::Idle
                    && worker.is_some()
                    && last_activity.elapsed() >= Duration::from_secs(cfg.unload_idle_secs)
                {
                    tracing::info!("unloading idle worker to reclaim memory");
                    shutdown_worker(&mut worker);
                }
            }
        }
    }

    tick_shutdown.store(true, Ordering::Relaxed);
    stop_capture(&mut capture);
    shutdown_worker(&mut worker);
    let _ = std::fs::remove_file(paths.socket_path());
    Ok(())
}

fn processing_timed_out(waiting: bool, since: &mut Option<Instant>, now: Instant) -> bool {
    if !waiting {
        *since = None;
        return false;
    }
    let started = since.get_or_insert(now);
    now.duration_since(*started) >= STOP_TIMEOUT
}

fn may_switch_language(sm: &StateMachine) -> bool {
    !sm.state().is_active() || sm.transcript().recoverable_text().is_none()
}

#[allow(clippy::too_many_arguments)]
fn start_session_flow(
    language: Language,
    paths: &SwarPaths,
    cfg: &Config,
    platform: &Arc<dyn Platform>,
    sm: &mut StateMachine,
    worker: &mut Option<WorkerProcess>,
    capture: &mut Option<ActiveCapture>,
    prebuffer: &mut AudioPrebuffer,
    session_started_at: &mut Option<Instant>,
    pending_stop_before_ready: &mut bool,
    audio_drained: &mut bool,
    live_insert: &mut LiveInsert,
    worker_restarts: &mut VecDeque<Instant>,
    subscribers: &mut Vec<UnixStream>,
    tx: &mpsc::Sender<InternalMsg>,
    spawn_ui_on_start: bool,
) -> DaemonResponse {
    // 1. Verify required models exist before starting capture.
    let store = ModelStore::pinned(paths.models_dir());
    let (asr_path, vad_path) = match store.resolve_paths(language) {
        Ok(p) => p,
        Err(err) => {
            broadcast(
                subscribers,
                &DaemonEvent::Error {
                    session_id: None,
                    code: err.code().into(),
                    message: format!(
                        "Install the {} model (`swar model install --lang {}`)",
                        language.english_name(),
                        language.code()
                    ),
                    recoverable_text: None,
                },
            );
            return error_resp(&err);
        }
    };

    // 2. Capture target window address BEFORE any overlay spawns.
    let target_window = platform.active_window().ok().map(|w| w.address);

    // 3. Transition state machine (rejects duplicate start!).
    let session_id = match sm.start(language, target_window) {
        Ok(id) => id,
        Err(err) => return error_resp(&err),
    };
    *session_started_at = Some(Instant::now());
    *pending_stop_before_ready = false;
    *audio_drained = false;
    live_insert.clear();
    prebuffer.clear();

    // 4. Start mic capture IMMEDIATELY so audio is buffered while the model loads!
    match start_capture_thread(session_id, cfg.microphone.as_deref(), tx.clone()) {
        Ok(cap) => {
            *capture = Some(cap);
        }
        Err(err) => {
            sm.cancel();
            *session_started_at = None;
            broadcast(
                subscribers,
                &DaemonEvent::Error {
                    session_id: Some(session_id.0),
                    code: err.code().into(),
                    message: err.to_string(),
                    recoverable_text: None,
                },
            );
            return error_resp(&err);
        }
    }

    // 5. Ensure worker process is running (with restart rate limit).
    if worker.is_none()
        && let Err(err) = spawn_worker(worker, worker_restarts, tx.clone())
    {
        stop_capture(capture);
        sm.cancel();
        *session_started_at = None;
        return error_resp(&err);
    }

    // 6. Tell worker to load (if needed) and start the session.
    if let Some(w) = worker.as_mut() {
        let cmd = WorkerControl::StartSession {
            session_id: session_id.0,
            language,
            asr_path,
            vad_path,
            threads: cfg.effective_threads(),
            low_cpu: cfg.low_cpu_mode(),
            keep_both_languages: cfg.keep_both_languages_loaded,
            hotwords: cfg.custom_dictionary.clone(),
        };
        if let Err(err) = send_control(&mut w.stdin, &cmd) {
            stop_capture(capture);
            shutdown_worker(worker);
            sm.cancel();
            *session_started_at = None;
            return error_resp(&err);
        }
    }

    // 7. Broadcast first: this removes sockets left by exited overlay processes.
    // A new overlay then subscribes and receives the current state snapshot.
    broadcast_state(subscribers, sm, *session_started_at);
    if spawn_ui_on_start && subscribers.is_empty() {
        launch_ui_overlay();
    }
    DaemonResponse::Ok { message: None }
}

fn stop_session_flow(
    sm: &mut StateMachine,
    _worker: &mut Option<WorkerProcess>,
    capture: &mut Option<ActiveCapture>,
    pending_stop_before_ready: &mut bool,
    _session_started_at: Option<Instant>,
    _subscribers: &mut Vec<UnixStream>,
) -> DaemonResponse {
    stop_capture(capture);
    if matches!(
        sm.state(),
        SessionState::Preparing | SessionState::Recording
    ) {
        // The audio pump sends AudioDrained after every PCM chunk, including the tail.
        // Finish only after that message has passed through the daemon's FIFO queue.
        *pending_stop_before_ready = true;
        return DaemonResponse::Ok { message: None };
    }
    error_resp(&SwarError::NoActiveSession)
}

fn finish_drained_session(
    sm: &mut StateMachine,
    worker: &mut Option<WorkerProcess>,
    pending_stop: &mut bool,
    started: Option<Instant>,
    subscribers: &mut Vec<UnixStream>,
) {
    if let Ok(sid) = sm.stop() {
        *pending_stop = false;
        if let Some(w) = worker.as_mut() {
            let _ = send_control(
                &mut w.stdin,
                &WorkerControl::FinishSession { session_id: sid.0 },
            );
        }
        broadcast_state(subscribers, sm, started);
    }
}

fn start_capture_thread(
    session_id: SessionId,
    preferred_device: Option<&str>,
    tx: mpsc::Sender<InternalMsg>,
) -> Result<ActiveCapture, SwarError> {
    // 10-second preallocated ring buffer absorbs full model cold load without dropping frames.
    let (session, mut handle) = CaptureSession::start(preferred_device, 10)?;
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop_flag);

    thread::spawn(move || {
        let Ok(mut resampler) = AudioResampler::new(handle.sample_rate, 1) else {
            let _ = tx.send(InternalMsg::AudioDisconnected { session_id });
            return;
        };
        let mut raw_batch = Vec::with_capacity(2048);
        let mut resampled = Vec::with_capacity(2048);
        let mut reported_overflow = false;

        while !stop_clone.load(Ordering::Relaxed) {
            if handle.metrics.disconnected() {
                let _ = tx.send(InternalMsg::AudioDisconnected { session_id });
                return;
            }
            if !reported_overflow && handle.metrics.overflowed() {
                reported_overflow = true;
                let _ = tx.send(InternalMsg::AudioOverflow { session_id });
            }

            raw_batch.clear();
            while raw_batch.len() < 1600 {
                match handle.consumer.pop() {
                    Ok(sample) => raw_batch.push(sample),
                    Err(_) => break,
                }
            }

            if raw_batch.is_empty() {
                thread::sleep(Duration::from_millis(12));
                continue;
            }

            let rms = handle.metrics.rms();
            let _ = tx.send(InternalMsg::AudioLevel { session_id, rms });

            resampled.clear();
            if resampler.push_mono(&raw_batch, &mut resampled).is_ok() && !resampled.is_empty() {
                let _ = tx.send(InternalMsg::AudioChunk {
                    session_id,
                    pcm_16k: resampled.clone(),
                });
            }
        }

        // Drain any trailing buffered samples after stop so the last syllable is never cut off.
        raw_batch.clear();
        while let Ok(sample) = handle.consumer.pop() {
            raw_batch.push(sample);
        }
        resampled.clear();
        if !raw_batch.is_empty() {
            let _ = resampler.push_mono(&raw_batch, &mut resampled);
        }
        let _ = resampler.flush(&mut resampled);
        if !resampled.is_empty() {
            let _ = tx.send(InternalMsg::AudioChunk {
                session_id,
                pcm_16k: resampled,
            });
        }
        let _ = tx.send(InternalMsg::AudioDrained { session_id });
    });

    Ok(ActiveCapture {
        _session: session,
        stop_flag,
    })
}

fn stop_capture(capture: &mut Option<ActiveCapture>) {
    if let Some(cap) = capture.take() {
        cap.stop_flag.store(true, Ordering::Relaxed);
        // Dropping `cap._session` immediately closes the microphone stream.
    }
}

fn spawn_worker(
    slot: &mut Option<WorkerProcess>,
    restarts: &mut VecDeque<Instant>,
    tx: mpsc::Sender<InternalMsg>,
) -> Result<(), SwarError> {
    let now = Instant::now();
    while restarts
        .front()
        .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60))
    {
        restarts.pop_front();
    }
    if restarts.len() >= MAX_WORKER_RESTARTS_PER_MIN {
        return Err(SwarError::WorkerFailed(
            "worker crashed repeatedly; wait a moment and try again".into(),
        ));
    }
    restarts.push_back(now);

    let exe = std::env::current_exe()
        .map_err(|e| SwarError::WorkerFailed(format!("cannot locate swar binary: {e}")))?;
    let mut child = Command::new(exe)
        .arg("worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| SwarError::WorkerFailed(format!("failed to spawn worker: {e}")))?;

    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| SwarError::WorkerFailed("worker stdin unavailable".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| SwarError::WorkerFailed("worker stdout unavailable".into()))?;
    let stdin = match TimedWorkerStdin::new(stdin, Duration::from_secs(3)) {
        Ok(stdin) => stdin,
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SwarError::WorkerFailed(format!(
                "cannot prepare bounded worker pipe: {err}"
            )));
        }
    };
    let worker_id = NEXT_WORKER_ID.fetch_add(1, Ordering::Relaxed);

    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            match recv_reply(&mut reader) {
                Ok(reply) => {
                    if tx
                        .send(InternalMsg::WorkerReply { worker_id, reply })
                        .is_err()
                    {
                        break;
                    }
                }
                Err(_) => {
                    let _ = tx.send(InternalMsg::WorkerExited { worker_id });
                    break;
                }
            }
        }
    });

    *slot = Some(WorkerProcess {
        id: worker_id,
        child,
        stdin: BufWriter::new(stdin),
        loaded_language: None,
    });
    Ok(())
}

fn shutdown_worker(slot: &mut Option<WorkerProcess>) {
    if let Some(mut w) = slot.take() {
        // This path runs only when idle or when the daemon is exiting. A
        // blocked worker must never stall the daemon's control loop.
        drop(w.stdin);
        let _ = w.child.kill();
        let _ = w.child.wait();
    }
}

fn handle_worker_crash(
    sm: &mut StateMachine,
    worker: &mut Option<WorkerProcess>,
    capture: &mut Option<ActiveCapture>,
    prebuffer: &mut AudioPrebuffer,
    subscribers: &mut Vec<UnixStream>,
) {
    if let Some(mut w) = worker.take() {
        let _ = w.child.kill();
        let _ = w.child.wait();
    }
    stop_capture(capture);
    prebuffer.clear();

    if let Some(sid) = sm.active_session_id() {
        // NEVER auto-paste after a crash; preserve recognized words for user recovery.
        let recovered = sm.fail_session(sid);
        broadcast(
            subscribers,
            &DaemonEvent::Error {
                session_id: Some(sid.0),
                code: "worker_failed".into(),
                message: "Processing failed".into(),
                recoverable_text: recovered,
            },
        );
        broadcast_state(subscribers, sm, None);
    }
}

fn launch_ui_overlay() {
    // Look next to current `swar` binary first, then fall back to PATH `swar-ui`.
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("swar-ui")));
    let bin = sibling
        .filter(|p| p.is_file())
        .unwrap_or_else(|| std::path::PathBuf::from("swar-ui"));
    if let Ok(child) = Command::new(bin)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        let _ = reap_child(child);
    }
}

fn reap_child(mut child: Child) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let _ = child.wait();
    })
}

fn emit_delivery_outcome(
    subscribers: &mut Vec<UnixStream>,
    session_id: u64,
    text: &str,
    incomplete: bool,
    outcome: DeliveryOutcome,
) {
    match outcome {
        DeliveryOutcome::Inserted { .. } => {
            broadcast(
                subscribers,
                &DaemonEvent::Delivered {
                    session_id,
                    mode: OutputMode::Insert,
                    message: "Inserted".into(),
                },
            );
        }
        DeliveryOutcome::CopiedOnly => {
            broadcast(
                subscribers,
                &DaemonEvent::Delivered {
                    session_id,
                    mode: OutputMode::Copy,
                    message: "Copied".into(),
                },
            );
        }
        DeliveryOutcome::FallbackCopied { reason } => {
            broadcast(
                subscribers,
                &DaemonEvent::Delivered {
                    session_id,
                    mode: OutputMode::Copy,
                    message: reason,
                },
            );
        }
        DeliveryOutcome::NeedsReview { reason } => {
            broadcast(
                subscribers,
                &DaemonEvent::NeedsReview {
                    session_id,
                    text: text.to_string(),
                    reason,
                    incomplete,
                    already_inserted: false,
                },
            );
        }
    }
}

fn broadcast_state(subscribers: &mut Vec<UnixStream>, sm: &StateMachine, started: Option<Instant>) {
    let snap = sm.snapshot();
    broadcast(
        subscribers,
        &DaemonEvent::StateChanged {
            session_id: snap.session_id.0,
            state: snap.state,
            language: snap.language,
            elapsed_ms: started.map_or(0, |t| t.elapsed().as_millis() as u64),
        },
    );
}

fn broadcast(subscribers: &mut Vec<UnixStream>, event: &DaemonEvent) {
    subscribers.retain_mut(|stream| write_frame(stream, event).is_ok());
}

fn error_resp(err: &SwarError) -> DaemonResponse {
    DaemonResponse::Error {
        code: err.code().to_string(),
        message: err.to_string(),
    }
}

fn take_review(
    pending: &mut Option<(SessionId, String, Option<String>)>,
    session_id: u64,
) -> Option<(SessionId, String, Option<String>)> {
    if pending
        .as_ref()
        .is_some_and(|(sid, _, _)| sid.0 == session_id)
    {
        pending.take()
    } else {
        None
    }
}

fn worker_event_matches(current_worker_id: Option<u64>, event_worker_id: u64) -> bool {
    current_worker_id == Some(event_worker_id)
}

fn worker_error_is_current(
    active_session: Option<SessionId>,
    reported_session: Option<u64>,
) -> bool {
    reported_session.is_none_or(|id| active_session == Some(SessionId(id)))
}

fn live_insert_step(
    platform: &dyn Platform,
    live: &mut LiveInsert,
    committed: &str,
    target_window: Option<&str>,
    terminal_paste_opt_in: bool,
) {
    let Some(delta) = live.delta(committed) else {
        live.blocked = true;
        return;
    };
    if delta.is_empty() {
        return;
    }
    let plan = DeliveryPlan {
        mode: OutputMode::Insert,
        target_window_address: target_window.map(ToString::to_string),
        terminal_paste_opt_in,
    };
    if matches!(
        deliver_text(platform, delta, &plan),
        DeliveryOutcome::Inserted { .. }
    ) {
        live.inserted.clear();
        live.inserted.push_str(committed);
    } else {
        live.blocked = true;
    }
}

fn append_history(paths: &SwarPaths, lang: Language, text: &str) -> Result<(), SwarError> {
    std::fs::create_dir_all(&paths.state_dir)
        .map_err(|e| SwarError::Storage(format!("cannot create state dir: {e}")))?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let entry = serde_json::json!({
        "timestamp": ts,
        "language": lang.code(),
        "text": text,
    });
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.history_file())
        .map_err(|e| SwarError::Storage(format!("cannot open history file: {e}")))?;
    writeln!(file, "{entry}")
        .map_err(|e| SwarError::Storage(format!("cannot write history: {e}")))?;
    Ok(())
}

/// Thread-safe client helper used by CLI subcommands.
pub fn send_daemon_request(
    paths: &SwarPaths,
    req: &ClientRequest,
) -> Result<DaemonResponse, SwarError> {
    let mut stream = UnixStream::connect(paths.socket_path()).map_err(|e| {
        SwarError::Protocol(format!(
            "cannot connect to swar daemon at {} ({e}). Start it with `swar daemon`.",
            paths.socket_path().display()
        ))
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    write_frame(&mut stream, req)?;
    read_frame(&mut stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use swar_platform::{ActiveWindow, PasteChord};
    use tempfile::tempdir;

    struct DummyPlatform;
    impl Platform for DummyPlatform {
        fn active_window(&self) -> Result<ActiveWindow, SwarError> {
            Ok(ActiveWindow {
                address: "0xdeadbeef".into(),
                class: "firefox".into(),
            })
        }
        fn copy_to_clipboard(&self, _text: &str) -> Result<(), SwarError> {
            Ok(())
        }
        fn send_paste_chord(&self, _chord: PasteChord) -> Result<(), SwarError> {
            Ok(())
        }
        fn hyprland_version(&self) -> Option<String> {
            Some("0.57.2".into())
        }
    }

    struct LiveTestPlatform {
        focus: Mutex<String>,
        copied: Mutex<Vec<String>>,
    }

    impl Platform for LiveTestPlatform {
        fn active_window(&self) -> Result<ActiveWindow, SwarError> {
            Ok(ActiveWindow {
                address: self.focus.lock().unwrap().clone(),
                class: "firefox".into(),
            })
        }
        fn copy_to_clipboard(&self, text: &str) -> Result<(), SwarError> {
            self.copied.lock().unwrap().push(text.to_string());
            Ok(())
        }
        fn send_paste_chord(&self, _chord: PasteChord) -> Result<(), SwarError> {
            Ok(())
        }
        fn hyprland_version(&self) -> Option<String> {
            None
        }
    }

    #[test]
    fn live_commits_append_once_and_stop_on_focus_change() {
        let platform = LiveTestPlatform {
            focus: Mutex::new("0x1".into()),
            copied: Mutex::new(Vec::new()),
        };
        let mut live = LiveInsert::default();
        live_insert_step(&platform, &mut live, "হ্যালো", Some("0x1"), false);
        live_insert_step(&platform, &mut live, "হ্যালো বিশ্ব", Some("0x1"), false);
        live_insert_step(&platform, &mut live, "হ্যালো বিশ্ব", Some("0x1"), false);
        assert_eq!(
            platform.copied.lock().unwrap().as_slice(),
            &["হ্যালো", " বিশ্ব"]
        );
        assert_eq!(live.inserted, "হ্যালো বিশ্ব");
        assert_eq!(live.delta("হ্যালো বিশ্ব"), Some(""));
        assert_eq!(live.delta("হ্যালো বিশ্ব আবার"), Some(" আবার"));

        *platform.focus.lock().unwrap() = "0x2".into();
        live_insert_step(&platform, &mut live, "হ্যালো বিশ্ব আবার", Some("0x1"), false);
        assert!(live.blocked);
        assert_eq!(live.delta("হ্যালো বিশ্ব আবার"), None);
        assert_eq!(platform.copied.lock().unwrap().len(), 2);
    }

    #[test]
    fn live_commit_rewrite_is_not_appended() {
        let platform = LiveTestPlatform {
            focus: Mutex::new("0x1".into()),
            copied: Mutex::new(Vec::new()),
        };
        let mut live = LiveInsert::default();
        live_insert_step(&platform, &mut live, "hello", Some("0x1"), false);
        live_insert_step(&platform, &mut live, "hullo", Some("0x1"), false);
        assert!(live.blocked);
        assert_eq!(platform.copied.lock().unwrap().as_slice(), &["hello"]);
    }

    #[test]
    fn spawned_ui_child_is_reaped() {
        let Ok(child) = Command::new("/usr/bin/true").spawn() else {
            panic!("test helper could not start");
        };
        let pid = child.id() as libc::pid_t;
        assert!(reap_child(child).join().is_ok());
        let mut status = 0;
        let result = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        assert_eq!(result, -1, "child was not reaped");
    }

    #[test]
    fn dead_overlay_subscriber_is_removed_before_launch_decision() {
        let Ok((server, client)) = UnixStream::pair() else {
            panic!("test socket pair could not be created");
        };
        drop(client);
        let mut subscribers = vec![server];
        let sm = StateMachine::new(Language::Bn);
        broadcast_state(&mut subscribers, &sm, None);
        assert!(subscribers.is_empty());
    }

    #[test]
    fn review_can_be_consumed_only_once_by_matching_session() {
        let mut pending = Some((SessionId(7), "editable text".into(), Some("0x1".into())));
        assert!(take_review(&mut pending, 8).is_none());
        assert!(pending.is_some());
        let taken = take_review(&mut pending, 7);
        assert!(matches!(taken, Some((SessionId(7), _, _))));
        assert!(take_review(&mut pending, 7).is_none());
    }

    #[test]
    fn stale_worker_events_cannot_affect_replacement() {
        assert!(worker_event_matches(Some(2), 2));
        assert!(!worker_event_matches(Some(2), 1));
        assert!(!worker_event_matches(None, 2));
        assert!(!worker_error_is_current(Some(SessionId(2)), Some(1)));
        assert!(worker_error_is_current(Some(SessionId(2)), Some(2)));
    }

    #[test]
    fn cold_load_audio_is_bounded_and_keeps_earliest_samples() {
        let mut prebuffer = AudioPrebuffer::default();
        assert!(prebuffer.push(vec![0.5; MAX_PREBUFFER_SAMPLES]));
        assert!(!prebuffer.push(vec![0.7]));
        assert_eq!(prebuffer.samples, MAX_PREBUFFER_SAMPLES);
        let chunks = prebuffer.take();
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0][0], 0.5);
        assert_eq!(prebuffer.samples, 0);
    }

    #[test]
    fn finishing_waits_for_audio_drain() {
        let mut sm = StateMachine::new(Language::Bn);
        let sid = sm.start(Language::Bn, None).unwrap();
        assert_eq!(sm.mark_recording(sid), TransitionOutcome::Accepted);
        let mut worker = None;
        let mut capture = None;
        let mut pending_stop = false;
        let mut subscribers = Vec::new();
        let response = stop_session_flow(
            &mut sm,
            &mut worker,
            &mut capture,
            &mut pending_stop,
            None,
            &mut subscribers,
        );
        assert!(matches!(response, DaemonResponse::Ok { .. }));
        assert!(pending_stop);
        assert_eq!(sm.state(), SessionState::Recording);
        finish_drained_session(
            &mut sm,
            &mut worker,
            &mut pending_stop,
            None,
            &mut subscribers,
        );
        assert_eq!(sm.state(), SessionState::Finalizing);
        assert!(!pending_stop);
    }

    #[test]
    fn stalled_stop_times_out_and_reset_clears_deadline() {
        let now = Instant::now();
        let mut since = None;
        assert!(!processing_timed_out(true, &mut since, now));
        assert!(!processing_timed_out(
            true,
            &mut since,
            now + STOP_TIMEOUT - Duration::from_millis(1)
        ));
        assert!(processing_timed_out(true, &mut since, now + STOP_TIMEOUT));
        assert!(!processing_timed_out(false, &mut since, now + STOP_TIMEOUT));
        assert_eq!(since, None);
    }

    #[test]
    fn language_change_does_not_discard_recognized_words() {
        let mut sm = StateMachine::new(Language::Bn);
        assert!(may_switch_language(&sm));
        let sid = match sm.start(Language::Bn, None) {
            Ok(id) => id,
            Err(err) => panic!("start failed: {err}"),
        };
        assert!(may_switch_language(&sm));
        assert_eq!(sm.mark_recording(sid), TransitionOutcome::Accepted);
        sm.apply_asr_event(
            sid,
            swar_core::AsrEvent::Commit {
                words: vec![swar_core::Word::new("হ্যালো", 0.0, 0.2, false)],
            },
        );
        assert!(!may_switch_language(&sm));
    }

    #[test]
    fn idle_shutdown_reaps_unresponsive_worker_promptly() {
        let mut child = match Command::new("sleep")
            .arg("30")
            .stdin(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(err) => panic!("test sleep process failed to start: {err}"),
        };
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            panic!("test child stdin missing");
        };
        let stdin = match TimedWorkerStdin::new(stdin, Duration::from_secs(1)) {
            Ok(stdin) => stdin,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("test worker stdin could not be prepared: {err}");
            }
        };
        let mut worker = Some(WorkerProcess {
            id: 1,
            child,
            stdin: BufWriter::new(stdin),
            loaded_language: None,
        });
        let start = Instant::now();
        shutdown_worker(&mut worker);
        assert!(worker.is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn daemon_status_config_and_shutdown_over_unix_socket() {
        let dir = tempdir().unwrap();
        let paths = SwarPaths {
            config_dir: dir.path().join("cfg"),
            data_dir: dir.path().join("data"),
            state_dir: dir.path().join("state"),
            runtime_dir: dir.path().join("run"),
        };
        let p_daemon = paths.clone();
        let handle = thread::spawn(move || {
            let _ = run_daemon_with_platform(p_daemon, Arc::new(DummyPlatform), false);
        });

        // Wait briefly for socket bind
        let mut ready = false;
        for _ in 0..40 {
            if paths.socket_path().exists() {
                ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(ready, "daemon socket never appeared");

        let status = send_daemon_request(&paths, &ClientRequest::Status).unwrap();
        assert!(matches!(status, DaemonResponse::Status(s) if s.state == SessionState::Idle));

        // Duplicate start without models installed returns ModelMissing/VadMissing cleanly without crashing daemon
        let start_resp = send_daemon_request(
            &paths,
            &ClientRequest::Start {
                language: Some(Language::Bn),
            },
        )
        .unwrap();
        assert!(matches!(start_resp, DaemonResponse::Error { .. }));

        // Daemon remains alive and accepts Shutdown
        let shutdown = send_daemon_request(&paths, &ClientRequest::Shutdown).unwrap();
        assert!(matches!(shutdown, DaemonResponse::Ok { .. }));
        handle.join().unwrap();
    }
}
