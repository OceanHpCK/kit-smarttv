#!/usr/bin/env bash
set -euo pipefail

# Đóng gói file cài đặt .deb (Debian / Ubuntu) cho remote-tivi-hub (100% Rust) kèm systemd service.
# Chạy từ thư mục gốc dự án: bash packaging/build-deb.sh

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VER="0.2.2"
ARCH="$(dpkg --print-architecture 2>/dev/null || echo amd64)"
OUT_DIR="${ROOT}/dist"
STAGE="${OUT_DIR}/deb-stage"
PKG="remote-tivi-hub_${VER}_${ARCH}.deb"

cd "$ROOT"
echo "=== [1/3] Biên dịch release remote-tivi-hub ==="
cargo build --release -p remote-tivi-hub

echo "=== [2/3] Tạo cấu trúc gói .deb ==="
rm -rf "$STAGE"
mkdir -p \
  "${STAGE}/DEBIAN" \
  "${STAGE}/usr/local/bin" \
  "${STAGE}/etc/systemd/system"

install -m 755 "${ROOT}/target/release/remote-tivi-hub" "${STAGE}/usr/local/bin/remote-tivi-hub"

cat > "${STAGE}/etc/systemd/system/remote-tivi-hub.service" <<'EOF'
[Unit]
Description=Remote Tivi Hub (Kit-SmartTV)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart=/usr/local/bin/remote-tivi-hub --cong 8770 --du-lieu /var/lib/remote-tivi
Restart=always
RestartSec=5
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=multi-user.target
EOF

cat > "${STAGE}/DEBIAN/control" <<EOF
Package: remote-tivi-hub
Version: ${VER}
Section: utils
Priority: optional
Architecture: ${ARCH}
Maintainer: OceanHpCK <18684941+OceanHpCK@users.noreply.github.com>
Description: Remote Tivi Hub (Kit-SmartTV) - 100% Rust
 Bo trung tam dieu khien Samsung, LG, Xiaomi/Redmi, hen gio xem TV,
 khoa dem nguoc, giai bai tap Lop 1-5 va kenh YouTube sach KidTiVi.
EOF

cat > "${STAGE}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
mkdir -p /var/lib/remote-tivi
chmod 700 /var/lib/remote-tivi
if command -v systemctl >/dev/null 2>&1; then
  systemctl daemon-reload || true
  systemctl enable --now remote-tivi-hub.service || true
fi
echo ""
echo "Da cai xong remote-tivi-hub!"
echo "Xem dia chi & ma PIN: sudo journalctl -u remote-tivi-hub.service -n 10 --no-pager"
EOF
chmod 755 "${STAGE}/DEBIAN/postinst"

cat > "${STAGE}/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = "remove" ] && command -v systemctl >/dev/null 2>&1; then
  systemctl disable --now remote-tivi-hub.service || true
fi
EOF
chmod 755 "${STAGE}/DEBIAN/prerm"

echo "=== [3/3] Đóng gói ${OUT_DIR}/${PKG} ==="
mkdir -p "$OUT_DIR"
dpkg-deb --build --root-owner-group "$STAGE" "${OUT_DIR}/${PKG}"
rm -rf "$STAGE"
ls -lh "${OUT_DIR}/${PKG}"
echo "Cài đặt trên Debian/Ubuntu bằng: sudo apt install ./dist/${PKG}"
