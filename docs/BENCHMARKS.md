# Swar Benchmarks

Recorded on the target Arch Linux + Hyprland machine.

## Environment
- **CPU**: 11th Gen Intel(R) Core(TM) i5-1135G7 @ 2.40GHz (8 threads, AVX2 + AVX-512 VNNI)
- **OS**: Arch Linux (kernel 7.3.11-arch1-2), Hyprland 0.57.2
- **TinyASR commit**: `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`
- **Swar commit**: none; this repository has no `HEAD` commit yet (working tree is untracked)
- **HuggingFace model revision**: `0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239`
- **Bangla model (`bn.tzf.gz`) SHA-256**: `acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791`
- **English model (`en-ru-uk.tzf.gz`) SHA-256**: `5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53`
- **Silero VAD (`silero_vad.onnx.gz`) SHA-256**: `4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13`
- **Installed, unpacked Bangla model SHA-256**: `4ffebaba81f6b29ea4a17e36c7027469b582ef53bd813c640176db3418bb8d04`
- **Installed, unpacked English model SHA-256**: `78ab8bfdf294829dcc804ec9403283bb9ce4e69483ea59812c49ea5934b7ee69`
- **Installed, unpacked VAD SHA-256**: `f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31`

## Targets vs Measured

| Metric | Target | Measured | Notes |
| --- | --- | --- | --- |
| Daemon idle RSS (worker unloaded) | ≤ 20 MiB | 5,520 KiB temporary; 6,160 KiB installed service | `/proc/<pid>/status` VmRSS after 2 s idle; installed service measured after Phase 5 restart |
| Worker warm RSS (one language) | ≤ 200 MiB | 66,316 KiB (64.76 MiB), Bangla | Installed worker after a live session, idle but still loaded; `/proc/<pid>/status` VmRSS |
| File transcription RTF (1/2/4 threads) | ≤ 0.20 | _Pending live run_ | Run `swar bench <file.wav> --lang bn --threads 1,2,4` |
| Dropped audio frames | 0 | _Pending live run_ | 10 s preallocated `rtrb` ring buffer |

## Phase 5 smoke measurements (31 Dec 2026)

The input was a generated **5-second, 16 kHz mono silent WAV**. It exercises model loading and the no-speech path only. Its decode RTF does **not** predict speech transcription speed or accuracy. `PeakRSS` is the process high-water mark; consecutive thread-count rows share one process and are not independent memory samples. The release binary was built from this working tree; there is no Swar commit to identify it by yet.

| Model | Threads | Load (ms) | Decode (s) | RTF | Peak RSS (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Bangla | 1 | 198 | 0.007 | 0.001 | 55.3 |
| Bangla | 2 | 190 | 0.006 | 0.001 | 56.1 |
| Bangla | 4 | 195 | 0.006 | 0.001 | 56.1 |
| English | 1 | 213 | 0.007 | 0.001 | 58.0 |
| English | 2 | 208 | 0.007 | 0.001 | 59.1 |
| English | 4 | 250 | 0.012 | 0.002 | 59.2 |

The real speech benchmark, live microphone drop count, first-word latency, stop-to-final latency, 50 start/stop cycles, and two-hour soak remain unmeasured. A live Hyprland session and consented speech samples are needed for those measurements.

## Clipboard hang investigation (31 Dec 2026)

On this same CPU and pinned Bangla/VAD model hashes above, the previous installed daemon stayed in `Finishing` while `swar status` failed after its 15-second request timeout. The daemon had a defunct `wl-copy` child and a live clipboard-serving descendant. The clipboard code waited for captured stderr to close, which the descendant kept open. After switching to a 3-second bounded wait for the original child and restarting the installed service, one `swar status` request completed in **2 ms** (wall time from `date +%s%N`). This is a single response measurement, not a latency distribution. The updated daemon RSS at that point was 14,120 KiB with the Bangla worker loaded at 66,316 KiB.

Live committed-word insertion, final paste latency, and app-specific typing behavior still need interactive microphone testing. No application text box was written to during these measurements.

## Phase 3–5 installed build check (31 Dec 2026)

Built from the current uncommitted Swar working tree with `cargo build --release --bins` and installed into `~/.local/bin`. Reference CPU: Intel Core i5-1135G7; TinyASR commit `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`; installed Bangla, English, and VAD SHA-256 hashes are the three unpacked hashes in Environment above (confirmed again with `sha256sum`). There is still no Swar `HEAD` commit.

| Measurement | Result | Method |
| --- | ---: | --- |
| Idle daemon RSS, worker unloaded | 5,988 KiB | `/proc/<systemd MainPID>/status` VmRSS after service restart |
| Idle daemon peak RSS | 5,988 KiB | Same process VmHWM |
| Local `swar status` latency | 2, 1, 1, 1, 1 ms | Five sequential wall-clock measurements via `date +%s%N`; no dictation active |
| GTK IPC dispatch on slow fake daemon | <100 ms | Unit test with server delaying 300 ms; measures calling-thread dispatch only |
| Final installed daemon RSS after bounded worker-pipe update | 5,796 KiB | `/proc/<systemd MainPID>/status` VmRSS; worker unloaded; same CPU and model hashes |
| Blocked worker-pipe recovery | 100 ms configured, <2 s test wall time | Unit test with child process that does not read stdin; bounds a single write, not ASR completion |

The 20-second stop watchdog and 3-second `hyprctl`/`wtype`/`wl-copy`/worker-pipe command timeouts are limits, not observed speech latency. The final installed `swar` and `swar-ui` SHA-256 hashes matched their release build artifacts. The Settings window started on the live Wayland session for a 4-second smoke check without stderr output; visual layout and interactions were not inspected. Insertion into real app text fields, CPU/RSS while speaking, and 50-cycle stability remain unmeasured on this build.
