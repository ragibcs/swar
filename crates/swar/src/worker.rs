use crate::sys::{TAG_CONTROL_JSON, TAG_PCM_F32_LE, read_pipe_frame, write_pipe_frame};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, BufReader, BufWriter};
use std::path::PathBuf;
use swar_core::{AsrEvent, Language, SwarError};
use swar_engine::AsrEngine;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WorkerControl {
    StartSession {
        session_id: u64,
        language: Language,
        asr_path: PathBuf,
        vad_path: PathBuf,
        threads: usize,
        low_cpu: bool,
        keep_both_languages: bool,
        hotwords: Vec<String>,
    },
    FinishSession {
        session_id: u64,
    },
    CancelSession {
        session_id: u64,
    },
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum WorkerReply {
    SessionReady {
        session_id: u64,
        language: Language,
        load_ms: u64,
    },
    Events {
        session_id: u64,
        events: Vec<AsrEvent>,
    },
    SessionFinished {
        session_id: u64,
    },
    Error {
        session_id: Option<u64>,
        message: String,
    },
}

pub fn send_control<W: io::Write>(w: &mut W, cmd: &WorkerControl) -> Result<(), SwarError> {
    let bytes = serde_json::to_vec(cmd).map_err(|e| SwarError::Protocol(e.to_string()))?;
    write_pipe_frame(w, TAG_CONTROL_JSON, &bytes)
}

pub fn send_pcm<W: io::Write>(
    w: &mut W,
    session_id: u64,
    samples: &[f32],
) -> Result<(), SwarError> {
    let mut buf = Vec::with_capacity(8 + samples.len() * 4);
    buf.extend_from_slice(&session_id.to_be_bytes());
    for &s in samples {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    write_pipe_frame(w, TAG_PCM_F32_LE, &buf)
}

pub fn send_reply<W: io::Write>(w: &mut W, reply: &WorkerReply) -> Result<(), SwarError> {
    let bytes = serde_json::to_vec(reply).map_err(|e| SwarError::Protocol(e.to_string()))?;
    write_pipe_frame(w, TAG_CONTROL_JSON, &bytes)
}

pub fn recv_reply<R: io::Read>(r: &mut R) -> Result<WorkerReply, SwarError> {
    let (tag, payload) = read_pipe_frame(r)?;
    if tag != TAG_CONTROL_JSON {
        return Err(SwarError::Protocol(format!(
            "unexpected worker reply tag {tag}"
        )));
    }
    serde_json::from_slice(&payload).map_err(|e| SwarError::Protocol(e.to_string()))
}

/// Main loop of `swar worker`. Runs in an isolated process so exiting reclaims all model RAM.
/// Note: NEVER logs transcript text or raw audio.
pub fn run_worker() -> Result<(), SwarError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());

    let mut engines: HashMap<Language, (AsrEngine, usize)> = HashMap::new();
    let mut pcm_scratch: Vec<f32> = Vec::with_capacity(8192);

    'outer: while let Ok((tag, payload)) = read_pipe_frame(&mut reader) {
        if tag != TAG_CONTROL_JSON {
            // Stale PCM arriving while no session is active is safely ignored.
            continue;
        }

        let cmd: WorkerControl = match serde_json::from_slice(&payload) {
            Ok(c) => c,
            Err(e) => {
                let _ = send_reply(
                    &mut writer,
                    &WorkerReply::Error {
                        session_id: None,
                        message: format!("invalid worker command: {e}"),
                    },
                );
                continue;
            }
        };

        match cmd {
            WorkerControl::Shutdown => break 'outer,
            WorkerControl::CancelSession { .. } | WorkerControl::FinishSession { .. } => {
                // No active session; ignore safely.
            }
            WorkerControl::StartSession {
                session_id,
                language,
                asr_path,
                vad_path,
                threads,
                low_cpu,
                keep_both_languages,
                hotwords,
            } => {
                if !keep_both_languages {
                    engines.retain(|&lang, _| lang == language);
                }

                let needs_load = engines
                    .get(&language)
                    .is_none_or(|(_, t)| *t != threads.clamp(1, 16));

                let mut load_ms = 0u64;
                if needs_load {
                    engines.remove(&language);
                    match AsrEngine::load(&asr_path, &vad_path, threads) {
                        Ok(engine) => {
                            load_ms = engine.load_duration().as_millis() as u64;
                            let actual_threads = engine.threads();
                            engines.insert(language, (engine, actual_threads));
                        }
                        Err(err) => {
                            let _ = send_reply(
                                &mut writer,
                                &WorkerReply::Error {
                                    session_id: Some(session_id),
                                    message: err.to_string(),
                                },
                            );
                            continue;
                        }
                    }
                }

                let Some((engine, _)) = engines.get(&language) else {
                    let _ = send_reply(
                        &mut writer,
                        &WorkerReply::Error {
                            session_id: Some(session_id),
                            message: "engine cache missing after load".into(),
                        },
                    );
                    continue;
                };

                let mut session = match engine.start_session(language, low_cpu, &hotwords) {
                    Ok(s) => s,
                    Err(err) => {
                        let _ = send_reply(
                            &mut writer,
                            &WorkerReply::Error {
                                session_id: Some(session_id),
                                message: err.to_string(),
                            },
                        );
                        continue;
                    }
                };

                if send_reply(
                    &mut writer,
                    &WorkerReply::SessionReady {
                        session_id,
                        language,
                        load_ms,
                    },
                )
                .is_err()
                {
                    break 'outer;
                }

                // Active session loop (holds &AsrEngine borrow cleanly until Finish/Cancel).
                loop {
                    let (ftag, fpayload) = match read_pipe_frame(&mut reader) {
                        Ok(frame) => frame,
                        Err(_) => break 'outer,
                    };

                    if ftag == TAG_PCM_F32_LE {
                        if fpayload.len() < 8 {
                            continue;
                        }
                        let sid = u64::from_be_bytes([
                            fpayload[0],
                            fpayload[1],
                            fpayload[2],
                            fpayload[3],
                            fpayload[4],
                            fpayload[5],
                            fpayload[6],
                            fpayload[7],
                        ]);
                        if sid != session_id {
                            continue;
                        }
                        pcm_scratch.clear();
                        for &chunk in fpayload[8..].as_chunks::<4>().0 {
                            pcm_scratch.push(f32::from_le_bytes(chunk));
                        }
                        if !pcm_scratch.is_empty() {
                            let events = session.push(&pcm_scratch);
                            if !events.is_empty()
                                && send_reply(
                                    &mut writer,
                                    &WorkerReply::Events { session_id, events },
                                )
                                .is_err()
                            {
                                break 'outer;
                            }
                        }
                        continue;
                    }

                    if ftag == TAG_CONTROL_JSON {
                        let inner: WorkerControl = match serde_json::from_slice(&fpayload) {
                            Ok(c) => c,
                            Err(_) => continue,
                        };
                        match inner {
                            WorkerControl::FinishSession { session_id: sid }
                                if sid == session_id =>
                            {
                                let events = session.finish();
                                if !events.is_empty() {
                                    let _ = send_reply(
                                        &mut writer,
                                        &WorkerReply::Events { session_id, events },
                                    );
                                }
                                let _ = send_reply(
                                    &mut writer,
                                    &WorkerReply::SessionFinished { session_id },
                                );
                                break;
                            }
                            WorkerControl::CancelSession { session_id: sid }
                                if sid == session_id =>
                            {
                                break;
                            }
                            WorkerControl::Shutdown => break 'outer,
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    Ok(())
}
