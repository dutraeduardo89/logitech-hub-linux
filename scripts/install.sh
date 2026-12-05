#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${HOME}/.local/bin"
SYSTEMD_USER_DIR="${HOME}/.config/systemd/user"
APPS_DIR="${HOME}/.local/share/applications"
ICONS_DIR="${HOME}/.local/share/icons/hicolor/scalable/apps"
ICONS_PNG_256="${HOME}/.local/share/icons/hicolor/256x256/apps"
ICONS_PNG_128="${HOME}/.local/share/icons/hicolor/128x128/apps"

cd "${ROOT_DIR}"

if ! command -v npm >/dev/null 2>&1 && [ -s "${HOME}/.nvm/nvm.sh" ]; then
    # shellcheck source=/dev/null
    . "${HOME}/.nvm/nvm.sh"
fi

echo "Preparing Tauri Linux sysdeps..."
"${ROOT_DIR}/scripts/setup-tauri-sysdeps.sh"

echo "Building Logitech Hub Linux desktop UI (React + Tailwind)..."
if [ ! -d "${ROOT_DIR}/ui/node_modules" ]; then
    npm --prefix "${ROOT_DIR}/ui" install --no-audit --no-fund
fi
npm --prefix "${ROOT_DIR}/ui" run build

echo "Building Logitech Hub Linux release binaries..."
cargo build --release -p pineapple-cli -p pineapple-gui

mkdir -p "${BIN_DIR}" "${SYSTEMD_USER_DIR}" "${APPS_DIR}" "${ICONS_DIR}" "${ICONS_PNG_256}" "${ICONS_PNG_128}"

install -m 0755 "target/release/logihub" "${BIN_DIR}/logihub"
install -m 0755 "target/release/logihub-gui" "${BIN_DIR}/logihub-gui"
ln -sf "${BIN_DIR}/logihub" "${BIN_DIR}/logitech-hub"

install -m 0644 "assets/logitech-hub-linux.png" "${ICONS_PNG_256}/logitech-hub-linux.png"
install -m 0644 "crates/pineapple-gui/icons/128x128.png" "${ICONS_PNG_128}/logitech-hub-linux.png"
rm -f "${ICONS_DIR}/logitech-hub-linux.svg"
install -m 0644 "assets/logitech-hub-linux.desktop" "${APPS_DIR}/logitech-hub-linux.desktop"
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "${HOME}/.local/share/icons/hicolor" || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "${APPS_DIR}" || true
fi

install -m 0644 "systemd/logitech-hub-linux.service" "${SYSTEMD_USER_DIR}/logitech-hub-linux.service"
if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload || true
fi

cat <<EOF

Installed binaries to ${BIN_DIR}:
  - logihub (unified CLI + daemon + tray, symlinked as logitech-hub)
  - logihub-gui (Tauri v2 desktop app)

Installed desktop launcher & icon:
  - ${APPS_DIR}/logitech-hub-linux.desktop
  - ${ICONS_PNG_256}/logitech-hub-linux.png

Installed user systemd unit:
  - ${SYSTEMD_USER_DIR}/logitech-hub-linux.service

Next steps:
1. Install rootless udev rules (requires sudo):
   sudo cp "${ROOT_DIR}/assets/70-logitech-hub-linux.rules" /etc/udev/rules.d/
   sudo udevadm control --reload-rules && sudo udevadm trigger

2. Enable and start the background daemon:
   systemctl --user enable --now logitech-hub-linux.service

3. Launch the tray or desktop app:
   logihub tray &
   logihub-gui
EOF
