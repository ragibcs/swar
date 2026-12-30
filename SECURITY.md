# Security & Privacy Policy

## Threat Model & Protections

- **Offline-first**: After models are installed, Swar makes zero network requests. Enabling **Offline mode** blocks model downloads as well.
- **No sensitive logging**: Swar never logs recognized transcript text, raw audio samples, or focused window titles.
- **Unix domain socket hardening**:
  - Socket lives at `$XDG_RUNTIME_DIR/swar/swar.sock`.
  - Parent directory permissions are enforced to `0700`; socket permissions `0600`.
  - Every incoming connection is authenticated via `SO_PEERCRED` (`uid == geteuid()`).
  - Messages use versioned length-prefixed framing with a 1 MiB hard cap.
- **Verified model installation**:
  - Downloads target a pinned HuggingFace commit (`0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239`).
  - Compressed size and SHA-256 are verified before unpacking.
  - Gzip decompression enforces a strict unpacked byte cap (anti-zip-bomb).
  - Unpacked models are smoke-tested with TinyASR before atomic rename into place; damaged files are quarantined without replacing any working model.
- **Safe input injection**:
  - Swar verifies `hyprctl activewindow -j` address before pasting.
  - Swar never presses `Enter` / `Return` in another application.
  - Swar never auto-pastes after an error or worker crash.
  - Terminal paste (`Ctrl+Shift+V`) is opt-in only.
- **Known limitation**: Because insertion uses Wayland clipboard (`wl-copy`), external clipboard managers may record pasted text.

## Reporting a Vulnerability

Please open a private security advisory on the repository or contact the maintainer directly without posting exploit payloads publicly.
