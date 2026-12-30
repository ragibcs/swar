# Swar (স্বর)

Offline Bangla (`bn`) and English (`en`) voice typing for **Arch Linux + Hyprland**, powered by [TinyASR](https://github.com/dkaraush/tinyasr) (Apache-2.0) and [TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) models.

**স্বর** হলো আর্চ লিনাক্স এবং হাইপারল্যান্ডের জন্য সম্পূর্ণ অফলাইন বাংলা ও ইংরেজি ভয়েস টাইপিং সফটওয়্যার। মডেল ইনস্টল করার পর কোনো ইন্টারনেট সংযোগ, অ্যাকাউন্ট বা GPU প্রয়োজন হয় না।

## Features / বৈশিষ্ট্যসমূহ

- **100% Offline after model install**: No cloud calls, no telemetry, no Python, no Electron.
- **Low-resource architecture**:
  - `swar daemon`: Tiny control process on `$XDG_RUNTIME_DIR/swar/swar.sock` (`0700`, `SO_PEERCRED` verified).
  - `swar worker`: Isolated TinyASR inference process that exits after idle timeout (default 5 min) so Linux reclaims all RAM.
  - `swar-ui`: Native GTK4 + `gtk4-layer-shell` overlay (`KeyboardMode::None` — never steals focus), started on demand and exits after hiding.
- **Safe Hyprland text delivery**: Verifies `hyprctl activewindow -j` address before pasting via `wl-copy` + `wtype` (`Ctrl+V`). Never presses Enter. Opens the Review window if focus changed or when pasting into a non-opted-in terminal.
- **Live Insert mode**: Appends TinyASR's stable committed words to the focused text box while you speak. The unfinished tail stays in the overlay; Stop inserts only the remaining final words. If focus changes or the committed text is rewritten, automatic insertion stops and the complete transcript is offered for review.
- **Privacy by default**: No audio written to disk, history off by default, never logs transcript text, audio, or window titles.

## Quick Start (Arch Linux + Hyprland)

### 1. System dependencies
```bash
sudo pacman -S --needed base-devel rust gtk4 gtk4-layer-shell wl-clipboard wtype pipewire-alsa noto-fonts
```

### 2. Build & install binaries
```bash
cargo build --release
install -Dm755 target/release/swar ~/.local/bin/swar
install -Dm755 target/release/swar-ui ~/.local/bin/swar-ui
```
*(Or build an Arch package with `cd packaging/arch && makepkg -si`.)*

### 3. Download pinned models (one-time, SHA-256 verified)
```bash
swar model install
swar doctor
```

### 4. Start the daemon (or enable the user unit)
```bash
swar daemon
# Or with systemd user service:
# systemctl --user enable --now swar.service
```

### 5. Add Hyprland keybindings
**Hyprland 0.55+ (Lua):**
```lua
hl.bind("SUPER + ALT + D", hl.dsp.exec_cmd("swar toggle"))
hl.bind("SUPER + SHIFT + D", hl.dsp.exec_cmd("swar cancel"))
-- Push-to-talk (optional)
hl.bind("SUPER + ALT + B", hl.dsp.exec_cmd("swar start"))
hl.bind("SUPER + ALT + B", hl.dsp.exec_cmd("swar stop"), { release = true })
```

**Legacy `hyprland.conf` (< 0.55):**
```ini
bind  = SUPER ALT, D, exec, swar toggle
bind  = SUPER SHIFT, D, exec, swar cancel
bind  = SUPER ALT, B, exec, swar start
bindr = SUPER ALT, B, exec, swar stop
```

## CLI Commands

- `swar toggle [--lang bn|en]` — Start or stop dictation
- `swar start [--lang bn|en]` / `swar stop` / `swar cancel` / `swar status`
- `swar model list` / `swar model install [--lang bn|en]` / `swar model remove <bn|en>`
- `swar transcribe <file> --lang bn|en [--format text|srt|vtt|json]`
- `swar bench <file> --lang bn|en [--threads 1,2,4]`
- `swar mic-preview --lang bn|en --seconds 10`
- `swar doctor` — Check Hyprland, tools, PipeWire/ALSA devices, and models
- `swar settings` / `swar first-run` — Open GTK4 Settings or 5-step onboarding

## Known Limits

- One language per dictation session (`bn` or `en`); mixed Bangla+English in a single sentence is not guaranteed.
- The language button at the right side of the recording overlay switches between বাংলা and English; switching during a recording starts a new session.
- Terminal paste (`Ctrl+Shift+V`) is opt-in (enable in Settings → General).
- Clipboard managers may retain pasted text in their clipboard history.
- Live Insert assumes the cursor stays in the same text field. Swar can verify the focused window, but cannot detect moving the cursor to another field inside that window.
- Password fields cannot be reliably detected across all Wayland/XWayland apps.
- Bangladeshi-accent Bangla WER should be validated with your own voice using `swar mic-preview` or `swar bench`.

## License

Swar is licensed under the [Apache License 2.0](LICENSE). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for upstream TinyASR, Silero VAD, and crate notices.

## Contributing another offline ASR engine

The engine crate exposes `AsrBackend` and `AsrSession` as the integration contract. A backend maps its partial/final output to `swar_core::AsrEvent`; audio capture, UI and safe delivery stay shared. The installed application currently ships with TinyASR only. Runtime selection, model installation for third-party engines, and additional adapters are not implemented yet. See [docs/RELEASING.md](docs/RELEASING.md) for packaging and release steps.
