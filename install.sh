#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="${HOME}/.local/bin"
SYSTEMD_DIR="${HOME}/.config/systemd/user"
APP_DIR="${HOME}/.local/share/applications"
ICON_DIR="${HOME}/.local/share/icons/hicolor/scalable/apps"

echo "==> Checking release binaries..."
if [[ ! -x "${ROOT_DIR}/target/release/swar" || ! -x "${ROOT_DIR}/target/release/swar-ui" ]]; then
    echo "==> Building release binaries (swar, swar-ui)..."
    (cd "${ROOT_DIR}" && cargo build --release --bins)
fi

echo "==> Installing binaries to ${BIN_DIR}..."
install -Dm755 "${ROOT_DIR}/target/release/swar" "${BIN_DIR}/swar"
install -Dm755 "${ROOT_DIR}/target/release/swar-ui" "${BIN_DIR}/swar-ui"

echo "==> Installing desktop entry and icon..."
install -Dm644 "${ROOT_DIR}/packaging/swar.svg" "${ICON_DIR}/swar.svg"
mkdir -p "${APP_DIR}"
sed "s|^Exec=.*|Exec=${BIN_DIR}/swar-ui --settings|" \
    "${ROOT_DIR}/packaging/swar.desktop" > "${APP_DIR}/swar.desktop"

echo "==> Installing systemd user service..."
mkdir -p "${SYSTEMD_DIR}"
sed "s|^ExecStart=.*|ExecStart=${BIN_DIR}/swar daemon|" \
    "${ROOT_DIR}/packaging/swar.service" > "${SYSTEMD_DIR}/swar.service"

if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload
    systemctl --user enable --now swar.service
    echo "==> Enabled and started swar.service"
fi

echo "==> Installing pinned TinyASR models (Bangla, English, Silero VAD)..."
"${BIN_DIR}/swar" model install

echo ""
echo "==> Running diagnostics..."
"${BIN_DIR}/swar" doctor

echo ""
echo "================================================================"
echo "Swar installed! Add these lines to your Hyprland 0.55+ Lua config:"
echo ""
cat "${ROOT_DIR}/packaging/hyprland-bindings.lua"
echo "================================================================"
