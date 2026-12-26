# Remote Tivi (Tauri + Rust)

App điện thoại điều khiển tivi Samsung, LG và Xiaomi/Redmi, nối thẳng vào tivi qua Wi-Fi, **không cần máy chủ**.
**Hướng chính hiện nay là bộ trung tâm trong `hub/`** (chạy trên điện thoại Android hoặc mini PC, iPhone dùng trình duyệt),
xem [hub/README.md](hub/README.md). App Tauri và bộ trung tâm dùng chung `core/` và `ui/`.

| Phần | Vai trò |
|---|---|
| `core/` | Lõi Rust: `samsung.rs` (REST 8001, WSS 8002), `lg.rs` (WSS 3001 hoặc WS 3000), `xiaomi.rs` (HTTP 6095), `ws.rs` (WebSocket dùng chung), `net.rs` (dò cổng, Wake-on-LAN), `lib.rs` (danh sách tivi) |
| `core/tests/` | Bài kiểm tra với tivi giả lập |
| `hub/` | Bộ trung tâm 24/24, phục vụ `ui/` cho trình duyệt |
| `src-tauri/` | Vỏ Tauri, mỗi lệnh gọi thẳng vào lõi |
| `ui/` | Giao diện, HTML và JS thuần, không cần bước build |

## Chạy trên Mac

    npm install
    npx tauri dev                   # chạy thử
    npx tauri build                 # ra target/release/bundle/macos/Remote Tivi.app
    cargo test -p tivi-core         # kiểm tra lõi

Thử giao diện khi không có tivi (mở hai cửa sổ lệnh):

    cargo run -p tivi-core --example tivi_gia -- /tmp/tivi-thu.json
    REMOTE_TIVI_FILE=/tmp/tivi-thu.json cargo run -p remote-tivi

## Android (chưa thử)

1. Cài Android Studio. Trong SDK Manager chọn thêm: SDK Platform, Build-Tools, Command-line Tools, **NDK (Side by side)**.
2. Đặt biến môi trường trong `~/.zshrc`, rồi mở cửa sổ lệnh mới:

       export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"
       export ANDROID_HOME="$HOME/Library/Android/sdk"
       export NDK_HOME="$ANDROID_HOME/ndk/$(ls -1 $ANDROID_HOME/ndk | tail -1)"

3. Thêm đích biên dịch và tạo dự án Android:

       rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
       npx tauri android init

4. Bật Gỡ lỗi USB trên điện thoại, cắm cáp, chạy `npx tauri android dev`.
5. Tạo APK: `npx tauri android build --apk`. APK phải được ký trước khi cài: https://v2.tauri.app/distribute/sign/android/

## iPhone (chưa thử)

1. Cài Xcode đầy đủ từ App Store, mở một lần, rồi chạy `sudo xcode-select -s /Applications/Xcode.app`.
2. Đăng nhập Apple ID trong Xcode, cài CocoaPods (`brew install cocoapods`).
3. Thêm đích biên dịch và tạo dự án iOS:

       rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios
       npx tauri ios init

4. `npx tauri ios dev --open`, chọn Team trong mục Signing, rồi chạy lên iPhone đang cắm cáp.

`Info.ios.plist` đã có câu xin quyền mạng nội bộ. Bật tivi từ xa (Wake-on-LAN) trên iPhone cần thêm quyền
`com.apple.developer.networking.multicast` do Apple duyệt; các tính năng khác không cần.

## Lưu ý

- Chưa thử với tivi thật. Samsung sẽ hỏi Cho phép lần đầu với tên "Remote Tivi".
- Danh sách tivi và token Samsung lưu ở thư mục dữ liệu của app (`tivi.json`), chỉ chủ máy đọc được.
- Redmi: chỉ bản MIUI TV/PatchWall (nội địa Trung Quốc). Bản Google TV cần giao thức khác.
- Dò tivi chỉ quét dải /24 của điện thoại; tivi ở dải khác thì dùng Nhập IP.
- Thêm hãng mới: viết một file như `core/src/lg.rs`, thêm vào `Brand` và các chỗ `match tv.brand` trong `lib.rs`.
