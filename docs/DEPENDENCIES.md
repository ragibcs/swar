# Dependencies & Licenses

Every direct dependency of Swar, why it is needed, and its SPDX license.

| Crate | Purpose | License |
| --- | --- | --- |
| `tinyasr` (vendored, commit `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`) | Offline INT4 Zipformer ASR + Silero VAD engine | Apache-2.0 |
| `serde` | Config, manifest, and IPC message serialization | MIT OR Apache-2.0 |
| `serde_json` | Length-delimited JSON IPC framing and `hyprctl -j` parsing | MIT OR Apache-2.0 |
| `toml` | User settings file (`$XDG_CONFIG_HOME/swar/config.toml`) | MIT OR Apache-2.0 |
| `thiserror` | Typed error definitions across crates | MIT OR Apache-2.0 |
| `tracing` | Structured diagnostics (strictly redacted; never logs text/audio/titles) | MIT |
| `tracing-subscriber` | CLI/daemon log formatting with env filters | MIT |
| `clap` | Command-line argument parser for `swar` | MIT OR Apache-2.0 |
| `cpal` | Audio capture via PipeWire's ALSA layer | Apache-2.0 |
| `rtrb` | Preallocated, lock-free SPSC ring buffer for real-time audio callback | MIT OR Apache-2.0 |
| `rubato` | Pure-Rust audio resampling to 16 kHz mono | MIT |
| `symphonia` | Pure-Rust streaming audio file decoding (WAV, FLAC, MP3, OGG) | MPL-2.0 |
| `ureq` | Small blocking HTTPS client for model downloads (disabled in offline mode) | MIT OR Apache-2.0 |
| `flate2` | Streaming gzip decompression for `.tzf.gz` and `.onnx.gz` | MIT OR Apache-2.0 |
| `sha2` | SHA-256 verification of downloaded model files | MIT OR Apache-2.0 |
| `libc` | `SO_PEERCRED` Unix socket UID check, `getrusage` RSS measurement, `nice`, and in-memory `memfd` capture of bounded `hyprctl` output | MIT OR Apache-2.0 |
| `gtk4` | Native GTK4 UI for overlay, review, settings, and onboarding windows | MIT |
| `gtk4-layer-shell` | Wayland layer-shell overlay without stealing keyboard focus | MIT |
| `tempfile` (dev-dependency) | Temporary directories in automated tests | MIT OR Apache-2.0 |

Runtime external tools (Arch Linux packages):
- `wl-clipboard` (`wl-copy`) — UTF-8 Wayland clipboard
- `wtype` — Wayland key chord (`Ctrl+V` / `Ctrl+Shift+V`)
- `hyprland` (`hyprctl`) — Active window address & Hyprland version check
- `pipewire`, `pipewire-alsa`, `alsa-lib` — Audio capture
- `gtk4`, `gtk4-layer-shell` — Native Wayland UI
