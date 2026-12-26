#!/bin/sh
# Dựng file chạy cho Android (Termux), mini PC Linux và Windows. Cần Docker. Kết quả ở hub/ban-chay/.
set -e
cd "$(dirname "$0")/.."
mkdir -p hub/ban-chay
docker run --rm --name remote-tivi-dung -v "$PWD":/src:ro -v "$PWD/hub/ban-chay":/out \
  -v "$HOME/.cargo/registry":/usr/local/cargo/registry rust:1-slim-trixie sh -ec '
  dpkg --add-architecture arm64 && dpkg --add-architecture amd64
  apt-get update -qq
  apt-get install -y -qq --no-install-recommends clang llvm gcc-mingw-w64-x86-64 musl-dev:arm64 musl-dev:amd64 >/tmp/apt 2>&1 || { tail -20 /tmp/apt; exit 1; }
  rustup -q target add aarch64-unknown-linux-musl x86_64-unknown-linux-musl x86_64-pc-windows-gnu
  mkdir /w && cp -r /src/Cargo.toml /src/Cargo.lock /src/core /src/hub /src/ui /w && cd /w
  sed -i "s/, \"src-tauri\"//" Cargo.toml
  # musl: file chạy độc lập, không cần thư viện của máy đích
  export CC_aarch64_unknown_linux_musl=clang CC_x86_64_unknown_linux_musl=clang
  export CFLAGS_aarch64_unknown_linux_musl="-isystem /usr/include/aarch64-linux-musl"
  export CFLAGS_x86_64_unknown_linux_musl="-isystem /usr/include/x86_64-linux-musl"
  export AR_aarch64_unknown_linux_musl=llvm-ar AR_x86_64_unknown_linux_musl=llvm-ar
  export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
  cargo build -q --release -p remote-tivi-hub --target aarch64-unknown-linux-musl \
    --target x86_64-unknown-linux-musl --target x86_64-pc-windows-gnu
  cp target/aarch64-unknown-linux-musl/release/remote-tivi-hub /out/remote-tivi-hub-android
  cp target/x86_64-unknown-linux-musl/release/remote-tivi-hub /out/remote-tivi-hub-linux
  cp target/x86_64-pc-windows-gnu/release/remote-tivi-hub.exe /out/remote-tivi-hub.exe'
ls -la hub/ban-chay
