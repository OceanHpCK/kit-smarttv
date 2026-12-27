# Remote Tivi (Kit-SmartTV) — 100% Rust

> 🌐 **Trang web hướng dẫn cài đặt & sử dụng chi tiết:** **https://oceanhpck.github.io/kit-smarttv/**

Hệ thống điều khiển & kiểm soát giờ xem Smart TV (**Samsung Tizen**, **LG webOS**, **Xiaomi/Redmi MIUI TV**) viết hoàn toàn bằng **Rust** — hoạt động trong mạng LAN nội bộ, không phụ thuộc máy chủ ngoài, tích hợp **tự đếm giờ theo ngày, khung giờ ngủ/học, chế độ Bố Mẹ xem, giải bài tập Lớp 1–5 trên TV, báo cáo 7 ngày, cảnh báo Telegram và KidTiVi (kênh YouTube sạch chặn Shorts)**.

---

## Sơ đồ & Quy trình hoạt động

![Sơ đồ kiến trúc và quy trình hoạt động Remote Tivi](docs/architecture.svg)

```mermaid
sequenceDiagram
    participant P as 📱 Điện thoại Phụ huynh (LAN / 4G)
    participant H as 🖥️ Bộ trung tâm Rust (:8770)
    participant T as 📺 Smart TV (LG / Samsung / Xiaomi)

    P->>H: Đăng nhập PIN (6–20 số) & đặt luật giám sát
    Note over H: Vòng giám sát 3 giây tự đếm giờ, đọc app đang mở, nhắc 10p & 2p
    H->>T: Hết giờ / Giờ ngủ / Đến bài tập → LG mở màn hình đỏ, Samsung tắt tivi
    T->>H: Bé chọn đáp án bằng Remote TV (hoặc bấm "Con xin xem thêm")
    alt Trả lời đúng
        H-->>T: Hiện chúc mừng 🎉 & tự bấm Back quay lại xem tiếp
    else Trả lời sai / Cố mở quá giờ
        H-->>T: Khóa lại trong vài giây & gửi cảnh báo Telegram cho bố mẹ
    end
```

---

## Kiến trúc dự án (100% Rust Backend)

| Thành phần | Vai trò |
|---|---|
| `core/` | Lõi Rust `tivi-core`: Samsung (REST 8001, WSS 8002), LG webOS (SSAP WSS 3001 / WS 3000, đọc app đang mở `getForegroundAppInfo`, âm lượng số, thông báo nổi `createToast`, mở URL), Xiaomi/Redmi (HTTP 6095), SSDP + quét `/24`, Wake-on-LAN, chẩn đoán nhanh (`diagnose`). |
| `hub/` | Bộ trung tâm Axum 24/24: `guard.rs` (tự đếm giờ ngày thường/cuối tuần reset 00:00 giờ VN, khung giờ ngủ/học, Bố Mẹ xem 2h, thưởng `+15p`, cảnh báo đỏ tức thì, loại trừ App/HDMI, thống kê 7 ngày, sinh bài tập Lớp 1–5), `telegram.rs` (cảnh báo Telegram bằng `rustls/ring`), `kidtv.rs` (kênh YouTube sạch qua Atom RSS, lọc Shorts, lịch sử video). |
| `ui/` | Giao diện web nhẹ nhúng thẳng vào binary Rust: `index.html` + `app.js` (3 tab + Sáng/Tối), `tv.html` (màn hình đỏ khóa & bài tập trên TV), `kidtv.html` (trình duyệt kênh YouTube sạch trên TV). |
| `src-tauri/` | App đa nền tảng (Android `.apk`, Windows `.exe`, Linux, macOS) nhúng trực tiếp `remote-tivi-hub` chạy ngầm cổng `8770` — 100% lõi Rust. |
| `packaging/` | Kịch bản xuất gói cài đặt: `build-deb.sh` (Linux `.deb`), `build-windows.sh` (Windows `.exe`), `build-apk.sh` (Android `.apk`). |

---

## Tính năng nổi bật

### 1. Điều khiển & Chẩn đoán Smart TV
- Hỗ trợ **Samsung Tizen**, **LG webOS** (đời mới & đời cũ), **Xiaomi/Redmi MIUI TV**.
- Đầy đủ phím điều hướng, media (`Tua lại`, `Phát`, `Tạm dừng`, `Tua tới`), thanh âm lượng số (LG), chuyển nguồn vào HDMI (LG), nhập chữ từ xa (LG), thêm ứng dụng thủ công theo mã app (Samsung), và nút **🩺 Kiểm tra nhanh** tình trạng cổng & ghép nối TV.

### 2. Tự động giám sát giờ xem & Thao tác nhanh cho phụ huynh
- **Tự động đếm giờ hàng ngày (UTC+7)**: tách riêng hạn mức **Ngày thường (T2–T6)** và **Cuối tuần (T7–CN)**, tự reset về 0 lúc `00:00` mỗi đêm.
- **Nhắc trước 10 phút & 2 phút** trực tiếp trên TV LG.
- **Khung giờ cấm cố định**: **Giờ ngủ** (hỗ trợ qua đêm, vd `21:00 – 07:00`) và **Giờ học bài** (`19:00 – 20:30`).
- **Thao tác 1 chạm**: **🎁 `+15p` Thưởng**, **👔 Bố Mẹ xem (2 tiếng)** (tạm miễn mọi luật & không tính giờ của con), **🔒 Khóa TV ngay**, **💬 Bắn cảnh báo đỏ tức thì** (`🍚 Ra ăn cơm`, `📚 Đi học bài`, `🌙 Đi ngủ thôi` hoặc tự gõ).
- **🛡️ Loại trừ App & cổng HDMI (TVBox/TV360)**: không tính giờ và không kéo về màn đỏ khi mở các app/cổng được miễn trừ (có nút `+ Thêm app đang mở trên TV`).

#### Khóa được tới đâu theo từng hãng

| Hãng | Đếm giờ & khóa |
|---|---|
| **LG** | Đầy đủ: màn hình đỏ, bài tập, KidTiVi, đếm theo từng ứng dụng |
| **Samsung** | Đếm giờ và **tắt tivi** khi hết giờ. Không hiện được màn hình đỏ và bài tập; chưa đọc được app đang mở |
| **Xiaomi/Redmi** | Chỉ điều khiển. Tivi không cho biết màn hình bật hay tắt nên hub không đếm giờ và không khóa |

### 3. Màn hình khóa & Giải bài tập toàn màn hình trên TV LG (`/tv/<id>/<khóa>`)
- **Nền đỏ toàn màn hình** khi hết giờ/bị khóa: hiện lời nhắn bố mẹ ghi, đồng hồ đếm ngược lớn, nút **Con nghỉ, tắt tivi**, nút **Con xin xem thêm** (giới hạn số lượt/ngày — bé giải đúng 1 bài tập được cộng phút thưởng!) và nút **Bố mẹ** (bàn phím số PIN mở khóa).
- **Bài tập theo lớp (Lớp 1 → Lớp 5)**: **Toán** (sinh phép tính tự động), **Tiếng Việt**, **Tiếng Anh**, **Tổng hợp** — điều khiển trực tiếp bằng phím mũi tên + OK trên remote TV thật.
- Tự kéo TV về màn đỏ trong vài giây nếu bé cố thoát ra YouTube/ứng dụng khác khi đang bị khóa.

### 4. Báo cáo 7 ngày, Telegram & KidTiVi (Kênh YouTube sạch)
- **📊 Thống kê 7 ngày**: biểu đồ cột số phút xem 7 ngày gần nhất, phân bổ phút theo từng ứng dụng, và đếm số lần bé cố mở TV quá giờ hôm nay.
- **✈️ Cảnh báo Telegram**: nhập `Bot Token` + `Chat ID` để nhận thông báo tức thì khi bé cố mở TV quá giờ, hết giờ xem hoặc xin xem thêm (có nút `🧪 Gửi thử`).
- **🎬 KidTiVi (LG)**: bố mẹ duyệt danh sách kênh YouTube an toàn (nhập `@handle`, link kênh hoặc `UC...`), tự lọc bỏ YouTube Shorts, phát toàn màn hình trên TV không có ô tìm kiếm tự do, lưu lịch sử từng video bé đã xem; hỗ trợ **Khóa YouTube gốc (LG) → tự chuyển sang KidTiVi**.

### 5. Bảo mật & Cách thay đổi mã PIN (6–20 chữ số)
- Hỗ trợ mã PIN từ **6 đến 20 chữ số** (khuyến nghị đặt dài 8–12 số nếu mở truy cập từ xa qua Cloudflare Tunnel 4G), so sánh băm hằng thời gian, khóa tạm 1 phút sau 5 lần sai.
- **Đổi PIN trên web**: kéo xuống tab *Điều khiển* → bấm **Đổi mã PIN** → nhập PIN hiện tại → nhập PIN mới (6–20 số, hoặc để trống để tự sinh).
- **Đổi PIN bằng dòng lệnh**:
  ```bash
  remote-tivi-hub --dat-pin 24681099    # đặt PIN tùy chọn (6–20 chữ số)
  remote-tivi-hub --doi-pin             # sinh ngẫu nhiên 6 số mới
  ```
- **Trong container Droidspaces `debian`**:
  ```bash
  sudo droidspaces --name=debian run -- bash -lc '
    systemctl stop remote-tivi-hub.service
    su - duong -c "timeout 2 /usr/local/bin/remote-tivi-hub --cong 8770 --du-lieu /home/duong/.remote-tivi --dat-pin 24681099 || true"
    systemctl start remote-tivi-hub.service
    journalctl -u remote-tivi-hub.service -n 6 --no-pager
  '
  ```

---

## Xuất gói cài đặt đa nền tảng (`.apk`, `.exe`, `.deb`, Linux)

Toàn bộ logic ứng dụng đều viết bằng **Rust** (dùng `ring` + `rustls`, không phụ thuộc OpenSSL nên biên dịch chéo rất gọn):

| Nền tảng | File đầu ra | Cách biên dịch |
|---|---|---|
| **Linux (Debian / Ubuntu)** | `dist/remote-tivi-hub_0.2.2_amd64.deb` (kèm systemd) | `bash packaging/build-deb.sh` → cài bằng `sudo apt install ./dist/remote-tivi-hub_*.deb` |
| **Windows (x86-64)** | `dist/remote-tivi-hub.exe` (độc lập) hoặc bộ cài NSIS `.exe` | `bash packaging/build-windows.sh` (cần `gcc-mingw-w64-x86-64`) hoặc `npx tauri build --bundles nsis` trên Windows |
| **Android (`.apk` gốc)** | `dist/*.apk` (nhúng sẵn hub 24/24 cổng 8770) | `bash packaging/build-apk.sh` (cần JDK 17 + Android SDK/NDK) |
| **Android Termux / Linux / Win cùng lúc** | `hub/ban-chay/*` | `./hub/dung-ban-chay.sh` (cần Docker) |

### Mở truy cập từ xa qua 4G (Cloudflare Tunnel)
Nếu chạy trên server/container đã có `cloudflared` (như container Debian Droidspaces), chỉ cần trỏ thêm 1 hostname (ví dụ `tivi.tenmien.vn`) tới `http://127.0.0.1:8770` và đặt mã PIN dài 8–12 chữ số để bố mẹ theo dõi, thưởng `+15p`, khóa TV hoặc gửi tin *"Ra ăn cơm"* từ bất kỳ đâu qua 4G.

---

## Kiểm thử & Phát triển
```bash
cargo fmt --check
node --check ui/app.js
cargo test -p tivi-core -p remote-tivi-hub
```
