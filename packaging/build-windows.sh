#!/usr/bin/env bash
set -euo pipefail

# Xuất file Windows .exe độc lập (remote-tivi-hub.exe) bằng Rust cross-compile (x86_64-pc-windows-gnu).
# Trên Linux cài trước: sudo apt-get install -y gcc-mingw-w64-x86-64
# Trên Windows chạy thẳng: cargo build --release -p remote-tivi-hub

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if ! command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
  echo "Chưa cài trình liên kết MinGW trên Linux. Cài 1 lệnh: sudo apt-get install -y gcc-mingw-w64-x86-64" >&2
  echo "Hoặc chạy ./hub/dung-ban-chay.sh (Docker) / GitHub Actions để tự build remote-tivi-hub.exe." >&2
  exit 1
fi

rustup target add x86_64-pc-windows-gnu
cargo build --release -p remote-tivi-hub --target x86_64-pc-windows-gnu
mkdir -p dist
cp target/x86_64-pc-windows-gnu/release/remote-tivi-hub.exe dist/remote-tivi-hub.exe
ls -lh dist/remote-tivi-hub.exe
