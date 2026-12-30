#!/usr/bin/env bash
set -euo pipefail

if command -v systemctl >/dev/null 2>&1; then
    systemctl --user disable --now swar.service 2>/dev/null || true
    rm -f "${HOME}/.config/systemd/user/swar.service"
    systemctl --user daemon-reload 2>/dev/null || true
fi

rm -f "${HOME}/.local/bin/swar" \
      "${HOME}/.local/bin/swar-ui" \
      "${HOME}/.local/share/applications/swar.desktop" \
      "${HOME}/.local/share/icons/hicolor/scalable/apps/swar.svg"

echo "Swar binaries and desktop integration removed."
echo "User data kept at ~/.config/swar and ~/.local/share/swar (delete manually if desired)."
