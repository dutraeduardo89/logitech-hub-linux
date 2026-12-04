#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${HOME}/.local/bin"
SYSTEMD_USER_DIR="${HOME}/.config/systemd/user"
APPS_DIR="${HOME}/.local/share/applications"
ICONS_DIR="${HOME}/.local/share/icons/hicolor/scalable/apps"

cd "${ROOT_DIR}"

echo "Building Logitech Hub Linux release binaries..."
cargo build --release --workspace

mkdir -p "${BIN_DIR}" "${SYSTEMD_USER_DIR}" "${APPS_DIR}" "${ICONS_DIR}"

for bin in logihub-daemon logihub logihub-tray logihub-gui; do
    install -m 0755 "target/release/${bin}" "${BIN_DIR}/${bin}"
done
ln -sf "${BIN_DIR}/logihub" "${BIN_DIR}/logitech-hub"

install -m 0644 "assets/logitech-hub-linux.svg" "${ICONS_DIR}/logitech-hub-linux.svg"
install -m 0644 "assets/logitech-hub-linux.desktop" "${APPS_DIR}/logitech-hub-linux.desktop"
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "${APPS_DIR}" || true
fi

install -m 0644 "systemd/logitech-hub-linux.service" "${SYSTEMD_USER_DIR}/logitech-hub-linux.service"
if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload || true
fi

cat <<EOF

Installed binaries to ${BIN_DIR}:
  - logihub-daemon
  - logihub (symlinked as logitech-hub)
  - logihub-tray
  - logihub-gui

Installed desktop launcher & icon:
  - ${APPS_DIR}/logitech-hub-linux.desktop
  - ${ICONS_DIR}/logitech-hub-linux.svg

Installed user systemd unit:
  - ${SYSTEMD_USER_DIR}/logitech-hub-linux.service

Next steps:
1. Install rootless udev rules (requires sudo):
   sudo cp "${ROOT_DIR}/assets/70-logitech-hub-linux.rules" /etc/udev/rules.d/
   sudo udevadm control --reload-rules && sudo udevadm trigger

2. Enable and start the background daemon:
   systemctl --user enable --now logitech-hub-linux.service

3. Launch the tray or desktop app:
   logihub-tray &
   logihub-gui
EOF
