# Swar: Build Plan for Antigravity

৩১ ডিসে, ২০২৬ · @Albart RAgib

## How to use this plan

Build Swar in seven phases, one Antigravity conversation per phase, and move on only when that phase’s gate passes.

1. Create an empty git repository named `swar`.
2. Download this doc as Markdown and save it as `docs/PLAN.md`.
3. Copy the rules below into `AGENTS.md` at the repository root. Antigravity [loads that file as an always-on rule](https://antigravity.google/docs/rules.md).
4. Select Gemini Neon at High. Neon needs [a paid plan such as Google AI Pro or Ultra](https://antigravity.google/docs/models/); it is not on Free or Plus.
5. Paste one phase prompt, read the agent’s plan before it writes code, then run the gate yourself on your own machine.
6. Commit after every passed gate.

Use Extra thinking for Phases 0, 2 and 3, where the hard problems are. If quota runs low, try Orchestrator (Neon), which plans with Neon and hands the coding to a cheaper model.

```markdown
# AGENTS.md: rules for Swar
Read docs/PLAN.md before any task. Work only on the phase named in the prompt.

## Never
- Never guess the TinyASR API. Read the source at the pinned commit first.
- Never add Python, Electron, a web view, cloud calls or telemetry.
- Never do allocation, locking, logging or I/O in the audio callback.
- Never press Enter in another app. Never auto-paste after an error or crash.
- Never log transcript text, audio or window titles.
- Never use unwrap/expect on I/O, device, permission or model paths.
- Never add a dependency without stating why and its license.
- Never claim a test passed unless you ran it. List what you could not test.

## Always
- Run: cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
- Write the test with the code.
- Record measurements in docs/BENCHMARKS.md with CPU, commit and model hash.
- End each task with: changed files, commands run, results, open risks.
```

## Product scope

Swar is offline Bangla and English voice typing for Arch Linux with Hyprland: press a key, speak, check the text, and it lands in your app.

| Version | Includes | Leaves out |
| --- | --- | --- |
| 0.1 (CLI) | Model install, WAV transcription, mic preview, `doctor` | Any GUI |
| 0.2 (MVP) | Daemon, overlay, review window, settings, clipboard and paste | History, extra audio formats |
| 0.3 (beta) | FLAC, MP3, OGG, SRT/VTT, opt-in history, dictionary | Auto language |
| Later | Auto bn/en, portal shortcuts, KDE and GNOME, Fcitx5 |  |

Out of scope for now: translation, summaries, speaker labels, voice commands that run programs, and AI rewriting.

Hard rules:

- After model install, everything works with the network off.
- No account, subscription, Python runtime or GPU requirement.
- One language per session. Mixed Bangla and English in one sentence is not promised.
- A failure never loses the words already recognized.
- Audio is not written to disk, and history is off, by default.

## Verified facts and risks

TinyASR fits this project, but it is new and changing fast, so pin both the code commit and the model revision.

| Topic | Finding (checked 31 Dec 2026) | What to do |
| --- | --- | --- |
| License | The repo [moved from GPL-3.0-or-later to Apache-2.0](https://github.com/dkaraush/tinyasr/commit/ded454fb883c967cbb970a866170ada4b7f85fc9) on 29 Dec. Older pages still say GPL. | Pin that commit or later. Read LICENSE and the model card before release. |
| Model files | Bangla pack 34.2 MiB and `en-ru-uk` 31.9 MiB, per the [model card](https://huggingface.co/TelegramMessenger/TinyASR) | Download only these |
| Accuracy | Upstream reports FLEURS WER of 14.4% for Bangla and 7.8% for English ([model card](https://huggingface.co/TelegramMessenger/TinyASR)) | Test with your own voice in Phase 0 |
| Extra model | Silero VAD ships separately and [the library requires it](https://github.com/mousse-agent/mousse/pull/4375) | Put it in the manifest |
| Events | [Partial, Commit and Replace](https://github.com/dkaraush/tinyasr/blob/main/include/tinyasr.h); Replace rewrites all committed words when paragraphing is on | Handle all; leave paragraphing off in the MVP |
| Language | [One code per session](https://github.com/dkaraush/tinyasr/blob/main/include/tinyasr.h) | Switching language starts a new session |
| Speed on Linux | [One third-party test](https://computingforgeeks.com/telegram-tinyasr-linux/): 15x realtime on 1 thread, 25x on 2, 26x on 4 (4-vCPU Xeon) | Default to 2 threads, then measure |
| Memory | Same test: 146 to 171 MiB peak on a long file | Budget about 200 MiB for the engine |
| Model loading | Same test: gzipped model files are rejected | Unpack at install time |
| Hyprland config | [Lua replaces the old syntax from 0.55](https://wiki.hypr.land/0.55.0/Configuring/Basics/Binds/) | Give both binding examples |

Open risks: real Bangladeshi-accent accuracy is unknown, and paste behavior differs between apps. Phase 0 tests both before any UI work.

## Architecture and tech stack

A small always-on daemon does the control work, while the model and the UI live in processes that can exit and give their memory back.

```text
 Hyprland keybind ──> swar (CLI) ──┐
                                   ▼  Unix socket
 swar-ui (GTK4) <──events──> swar daemon ──> clipboard + paste
   starts when needed          (idle: tiny)
                                   │ pipes (PCM in, events out)
                                   ▼
                              swar worker (TinyASR)
                              exits after idle timeout
 mic ──> audio callback ──> ring buffer ──> resampler ──> worker
         (inside the daemon, open only while recording)
```

| Crate | Job |
| --- | --- |
| `swar-core` | State machine, transcript buffer, protocol, errors. No I/O. |
| `swar-engine` | Audio capture, resampling, TinyASR adapter, model install |
| `swar-platform` | Hyprland, clipboard, paste |
| `swar-ui` | GTK4 overlay, review and settings windows |
| `swar` | One binary: CLI, `daemon` and `worker` subcommands |

| Need | Choice | Why |
| --- | --- | --- |
| Language | Stable Rust, pinned in `rust-toolchain.toml` | Calls TinyASR directly, no FFI |
| UI | `gtk4` and `gtk4-layer-shell`, without libadwaita | Native; overlay sits above windows without taking focus |
| Capture | `cpal` through PipeWire’s ALSA layer | One route first |
| Audio queue | `rtrb` | Lock-free, preallocated |
| Resampling and files | `rubato`, `symphonia` (WAV first) | Pure Rust |
| Concurrency | Plain threads and channels | No async runtime unless a need appears |
| Download | `ureq`, `flate2`, `sha2` | Small, blocking, verifiable |
| Config and logs | `serde` + TOML, `tracing`, `thiserror` | Typed errors, redacted logs |
| Paste | `wl-clipboard` and `wtype` | Unicode-safe clipboard plus one paste chord |

Treat crate names as candidates: the agent checks the current version and license before adding one.

State machine: `Idle → Preparing → Recording → Finalizing → Ready → Delivering → Idle`. Every session has an ID, `cancel` works in any state, and events from an old session are dropped.

Transcript buffer: `Commit` appends, `Partial` replaces only the unfinished tail, `Replace` swaps all committed words. In Insert mode, committed words are appended to the focused app as they arrive; mutable partials stay in the overlay. At stop, only the remaining final suffix is inserted. If focus changes or committed text is rewritten, automatic insertion stops and Review keeps the full transcript.

Socket: `$XDG_RUNTIME_DIR/swar/swar.sock`, directory mode 0700, peer user checked, versioned length-limited messages.

Files: settings in `$XDG_CONFIG_HOME/swar/`, models in `$XDG_DATA_HOME/swar/models/`, history and logs in `$XDG_STATE_HOME/swar/`.

## UI design

The daily UI is one small overlay at the bottom of the screen that never takes keyboard focus; windows open only when you need to decide or configure something.

### Recording overlay (420 × 96)

```text
╭────────────────────────────────────────────────────╮
│ ● Recording  00:07   ▁▃▅▇▅▂          [ বাংলা ▾ ]   │
│ আজ আমি একটা নতুন ফাংশন লিখেছি আর …                  │
│                               [ Cancel ]  [ Stop ] │
╰────────────────────────────────────────────────────╯
```

Show the last two lines only. Finished words use full-contrast text; unfinished words are dimmed.

| State | Overlay shows | Actions |
| --- | --- | --- |
| Preparing | Spinner, “Loading model…” | Cancel |
| Recording | Red dot, timer, level, live text | Stop, Cancel, language |
| Finalizing | “Finishing…” | Cancel |
| Delivered | “Inserted” or “Copied”, gone after 1.5 s | Undo is not offered |
| Needs review | Opens the review window |  |
| Error | What happened and the next step | Retry, Copy, Close |

### Review window (560 × 360)

```text
┌ Swar: Review ─────────────────────────── ✕ ┐
│ Focus changed, so nothing was pasted.      │
│ ┌────────────────────────────────────────┐ │
│ │ editable transcript                    │ │
│ └────────────────────────────────────────┘ │
│ Raw ▢          [Discard] [Copy] [Insert]   │
└────────────────────────────────────────────┘
```

### Settings window (640 × 480, sidebar)

| Page | Controls |
| --- | --- |
| General | Default language, output: Review, Copy or Insert; autostart |
| Audio | Microphone, live level meter, test recording |
| Models | Install, remove, size, license, verify; offline switch |
| Shortcuts | Copyable Hyprland snippets, detected version |
| Text | Dictionary (0.3), digit and punctuation options |
| Performance | Low power or Balanced, unload after idle, keep both languages loaded |
| Privacy | History on or off, retention, delete all, clipboard warning |

### First run

Five steps: choose languages and download, test the mic, add the keybinding, dictate into a test box, choose the output mode. Swar shows the binding but never edits your Hyprland config.

### Visual rules

| Token | Value |
| --- | --- |
| Spacing | 4, 8, 12, 16, 24 px |
| Radius | 14 px overlay, 8 px controls |
| Fonts | System UI font, with Noto Sans Bengali as Bangla fallback |
| Text size | 15 px transcript, 13 px labels; follow system scaling |
| Colour | Follow system light and dark; one accent; red only for recording and errors |
| Motion | 120 ms fade; none when reduced motion is on |

State is always written as words, not shown by colour alone. Every control is reachable by keyboard and has an accessible name. Hit targets are at least 32 px. Bangla text must wrap without clipping vowel signs. Ship UI strings in English and Bangla.

## Performance and low-resource design

The biggest savings come from not keeping things running: close the mic, exit the UI, and unload the model when idle.

Targets are unmeasured goals. Revise them after Phase 0.

| Measure | Target |
| --- | --- |
| Daemon idle, model unloaded | ≤ 20 MiB RSS, about 0% CPU, no timer wakeups |
| Worker, one language warm | ≤ 200 MiB RSS |
| Everything while recording | ≤ 350 MiB RSS |
| First words on screen (warm) | ≤ 1.5 s, 95th percentile |
| Stop to final text, 5 to 30 s speech | ≤ 1.5 s, 95th percentile |
| File transcription | At most 0.2 s of work per second of audio |
| Dropped audio frames | 0 on the reference workload |

**Memory**

- Unload by ending the worker process after 5 idle minutes (configurable). The operating system then reclaims all of it.
- Load one language. Keeping both warm is opt-in.
- Start `swar-ui` on demand and exit it shortly after it hides.
- Skip paragraphing and language-ID models until a feature needs them.
- Decode long files in chunks; never hold the whole file as PCM.

**CPU and latency**

- Default to 2 inference threads; benchmark 1, 2 and 4.
- On key press, start capturing at once and buffer while the model loads, so the first word is kept.
- Reuse buffers. No allocation in the steady-state audio path.
- Send overlay updates at most 10 times a second, and only when something changed.
- Draw the level meter from one RMS value per update.
- Compare GTK renderers (`GSK_RENDERER=cairo` against the default) for memory and CPU, and keep the winner.
- Run file jobs at lower priority and pause them during live dictation.

**Binary**

```toml
[profile.release]
opt-level = 3
lto = "fat"
codegen-units = 1
strip = true
```

Ship a generic x86\_64 build and rely on TinyASR’s runtime SIMD detection; `target-cpu=native` is for your own machine only.

**Method:** measure before optimizing. Add `swar bench <file.wav>` in Phase 1 that prints load time, realtime factor, peak RSS and threads. Use `perf` and `heaptrack` only when a target is missed.

## Hyprland, errors and privacy

Use Hyprland keybindings that call the CLI, and paste only when Swar can confirm you are still in the same window.

Hyprland 0.55 or later:

```lua
hl.bind("SUPER + D", hl.dsp.exec_cmd("swar toggle"))
hl.bind("SUPER + SHIFT + D", hl.dsp.exec_cmd("swar cancel"))
-- push-to-talk
hl.bind("SUPER + B", hl.dsp.exec_cmd("swar start"))
hl.bind("SUPER + B", hl.dsp.exec_cmd("swar stop"), { release = true })
```

Old `hyprland.conf` syntax:

```ini
bind  = SUPER, D, exec, swar toggle
bind  = SUPER SHIFT, D, exec, swar cancel
bind  = SUPER, B, exec, swar start
bindr = SUPER, B, exec, swar stop
```

Pick keys that are free on your setup. Test releasing the modifier before the letter in push-to-talk. The overlay has no keyboard focus, so it cannot receive Escape; that is why cancel has its own binding.

**Insertion steps**

1. At start, save the window address from `hyprctl activewindow -j`.
2. At finish, read it again. If it differs or cannot be read, open Review.
3. Put UTF-8 text on the clipboard with `wl-copy`.
4. Send Ctrl+V with `wtype`. Terminals need Ctrl+Shift+V and are opt-in.
5. If anything fails, keep the text and offer Copy.

Never send Enter. Warn that clipboard managers may keep the text. Do not promise that password fields can be detected.

| Problem | User sees | Swar does |
| --- | --- | --- |
| Mic missing or unplugged | “Microphone disconnected” | Stops; never switches mic silently |
| Model missing | “Install the Bangla model” | Offers download; no fallback to another language |
| Corrupt download | “Model file is damaged” | Quarantines it, keeps the previous one |
| No speech | “No speech detected” | Inserts nothing |
| Audio queue overflow | “Part of the recording was missed” | Marks the result incomplete |
| Worker crash or timeout | “Processing failed” | Keeps visible text, restarts with a limit, no auto-paste |
| Disk full | “Could not save” | Offers Copy; does not claim success |

**Model install:** download to a staging file, check size and SHA-256 from a manifest in the release, unpack with a size limit, load once as a test, then rename into place.

**Privacy:** no telemetry, no background listening, no audio files, history off. The offline switch blocks downloads too.

## Build phases and prompts

Phase 0 decides whether the project works at all, so do not let the agent build UI before it passes.

### Phase 0: prove the risky parts

```text
Read docs/PLAN.md and AGENTS.md. Do Phase 0 only, as throwaway code in spikes/.
1. Find the latest TinyASR commit (must be Apache-2.0, ded454f or later). Read its README, LICENSE, Cargo.toml and src/lib.rs. Write docs/ENGINE_NOTES.md with the real Rust API, required model files, events and threading.
2. Spike A: transcribe my bn and en WAV files; report load time, realtime factor at 1, 2 and 4 threads, and peak RSS.
3. Spike B: live mic capture, resample to 16 kHz mono, stream to the engine, print events.
4. Spike C: after a 3 s delay, paste a Bangla sentence into the focused window with wl-copy and wtype.
Show me your plan first. Report what you could not run.
```

Gate: you read 20 Bangla and 20 English sentences of your own and accept the accuracy; Spike C works in your browser and editor. If Bangla is not good enough, stop and rethink the model.

### Phase 1: core and CLI

```text
Do Phase 1. Create the Cargo workspace from the Architecture section. Build swar-core (state machine, transcript buffer, typed errors) with tests for cancel, stale session events, and Commit/Partial/Replace. Build model install from a pinned manifest, `swar transcribe file.wav`, `swar bench`, and `swar doctor`. Pin engine commit and model revision.
```

Gate: tests pass; a truncated model and a wrong hash are rejected; transcription works with the network off.

### Phase 2: live audio and daemon

```text
Do Phase 2. Add capture with a preallocated lock-free ring buffer, resampling, the worker process, the Unix socket protocol, and start/stop/toggle/cancel/status. Capture must begin while the model is still loading. Add idle unload. Test device removal, queue overflow, worker kill and duplicate start.
```

Gate: 50 start/stop cycles with no leak or lost first word; killing the worker leaves the daemon usable.

### Phase 3: Hyprland delivery

```text
Do Phase 3. Implement swar-platform: target window check, clipboard, paste, terminal opt-in, and fallback to copy. Follow the insertion steps in the plan exactly. Put the platform behind a trait so tests use a fake.
```

Gate: the app matrix in Testing passes or each failure is written down.

### Phase 4: UI

```text
Do Phase 4. Build swar-ui from the UI design section: layer-shell overlay with no keyboard focus, review window, settings, first run. The UI only talks to the daemon over the socket and holds no business logic. Put strings in one table for English and Bangla. Show me screenshots of every state.
```

Gate: every overlay state looks right in light and dark; typing in your editor is never interrupted.

### Phase 5: reliability and speed

```text
Do Phase 5. Measure every target in the Performance section and record it in docs/BENCHMARKS.md. Fix the largest misses first, one change at a time, with before and after numbers. Then run a 2 hour soak test and fuzz the protocol and manifest parsers.
```

Gate: targets met, or the new number is recorded with a reason.

### Phase 6: package and release

```text
Do Phase 6. Add PKGBUILD, .desktop file, icon, optional systemd user unit, binding examples, README in English and Bangla, SECURITY.md, third-party notices and CI. Do not download models in the install script. Check that the names swar and swar-ui are free on the AUR and crates.io.
```

Gate: clean-chroot build, fresh install, upgrade and uninstall all work.

## Testing and release checklist

Unit tests cannot prove dictation works, so test with a real mic and a real Wayland session yourself.

| App | Bangla | English | Multiline | Focus change | Cancel |
| --- | --- | --- | --- | --- | --- |
| Firefox textarea |  |  |  |  |  |
| Chromium |  |  |  |  |  |
| VS Code |  |  |  |  |  |
| GTK editor |  |  |  |  |  |
| Qt editor |  |  |  |  |  |
| Kitty or Alacritty |  |  |  |  |  |
| One XWayland app |  |  |  |  |  |

- [ ] Quiet room, fan noise, laptop mic and headset all tried
- [ ] Names, numbers and technical words checked
- [ ] Silence inserts nothing
- [ ] Suspend and resume, then dictate again
- [ ] Unplug the mic while recording
- [ ] No duplicate paste after double key presses
- [ ] Network off: dictation still works
- [ ] Logs contain no transcript text
- [ ] Licenses and notices included
- [ ] Known limits listed in the README

Before claiming accuracy publicly, test a consented set of 20 or more speakers with held-out speakers, and report Bangla, English and mixed speech separately.
