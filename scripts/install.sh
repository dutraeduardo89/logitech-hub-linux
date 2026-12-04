#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${HOME}/.local/bin"
SYSTEMD_USER_DIR="${HOME}/.config/systemd/user"

cd "${ROOT_DIR}"

echo "Building Pineapple Hub release binaries..."
cargo build --release --workspace

mkdir -p "${BIN_DIR}" "${SYSTEMD_USER_DIR}"

for bin in pineapple-daemon pineapple-cli pineapple-tray pineapple-gui; do
    install -m 0755 "target/release/${bin}" "${BIN_DIR}/${bin}"
done
ln -sf "${BIN_DIR}/pineapple-cli" "${BIN_DIR}/pineapple"

install -m 0644 "systemd/pineapple-hub.service" "${SYSTEMD_USER_DIR}/pineapple-hub.service"
if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload || true
fi

cat <<EOF

Installed binaries to ${BIN_DIR}:
  - pineapple-daemon
  - pineapple-cli (symlinked as pineapple)
  - pineapple-tray
  - pineapple-gui

Installed user systemd unit:
  - ${SYSTEMD_USER_DIR}/pineapple-hub.service

Next steps:
1. Install rootless udev rules (requires sudo):
   sudo cp "${ROOT_DIR}/assets/70-pineapple-hub.rules" /etc/udev/rules.d/
   sudo udevadm control --reload-rules && sudo udevadm trigger

2. Enable and start the background daemon:
   systemctl --user enable --now pineapple-hub.service

3. Launch the tray or GUI:
   pineapple-tray &
   pineapple-gui
EOF
