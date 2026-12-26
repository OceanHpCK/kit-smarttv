#!/usr/bin/env bash
set -euo pipefail

# Hướng dẫn & kịch bản tự động xuất file Android .apk (100% lõi Rust + Tauri v2).
# Yêu cầu: JDK 17+, Android SDK + NDK (ANDROID_HOME, NDK_HOME) và Node.js (chỉ để gọi tauri-cli).
# Chạy: bash packaging/build-apk.sh

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if [[ -z "${ANDROID_HOME:-}" ]]; then
  echo "Thiếu biến môi trường ANDROID_HOME (Android SDK)." >&2
  echo "Gợi ý: cài Android Studio hoặc Android Command-line Tools (sdkmanager), hoặc chạy GitHub Actions release.yml để tự build .apk trên cloud." >&2
  exit 1
fi

if [[ -z "${NDK_HOME:-}" ]]; then
  NDK_DIR="$(ls -1d "${ANDROID_HOME}"/ndk/* 2>/dev/null | sort -V | tail -n 1 || true)"
  if [[ -n "$NDK_DIR" ]]; then
    export NDK_HOME="$NDK_DIR"
  else
    echo "Thiếu Android NDK (NDK_HOME). Cài bằng: sdkmanager 'ndk;27.2.12479018'" >&2
    exit 1
  fi
fi

echo "=== [1/4] Thêm Rust Android targets ==="
rustup target add aarch64-linux-android armv7-linux-androideabi

echo "=== [2/4] Cài @tauri-apps/cli (nếu chưa có) ==="
[[ -d node_modules/@tauri-apps/cli ]] || npm install

echo "=== [3/4] Khởi tạo dự án Android (nếu chưa có) ==="
[[ -d src-tauri/gen/android ]] || npx tauri android init

echo "=== [4/4] Xuất file APK (arm64-v8a) ==="
npx tauri android build --apk --target aarch64

mkdir -p dist
find src-tauri/gen/android/app/build/outputs/apk -name '*.apk' -exec cp {} dist/ \;
ls -lh dist/*.apk
echo ""
echo "Lưu ý: bản release unsigned cần ký (apksigner) trước khi cài, hoặc dùng bản debug APK để cài thử ngay."
