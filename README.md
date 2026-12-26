# Remote Tivi (Kit-SmartTV)

Hệ thống điều khiển tivi **Samsung (Tizen)**, **LG (webOS)** và **Xiaomi/Redmi (MIUI TV / PatchWall)** qua Wi-Fi/LAN nội bộ — tích hợp **hẹn giờ xem TV, khóa đếm ngược và thử thách giải bài tập (Lớp 1–5)** hiển thị toàn màn hình cho trẻ nhỏ.

Hướng triển khai chính là bộ trung tâm **`hub/`** (`remote-tivi-hub`): một file chạy Rust duy nhất bật 24/24 trên mini PC Linux, container Debian/Droidspaces, Windows hoặc điện thoại Android (Termux). Điện thoại iPhone/Android chỉ cần mở trình duyệt web (có thể thêm ra màn hình chính như app PWA).

---

## Sơ đồ & Quy trình hoạt động

![Sơ đồ kiến trúc và quy trình hoạt động Remote Tivi](docs/architecture.svg)

```mermaid
sequenceDiagram
    participant P as 📱 Điện thoại Phụ huynh
    participant H as 🖥️ Server remote-tivi-hub (:8770)
    participant T as 📺 Smart TV (LAN)

    P->>H: Đăng nhập PIN 6 số & cấu hình Hẹn giờ / Bài tập
    P->>H: Bấm "Bắt đầu" (vd: xem 15p, hỏi bài mỗi 5p)
    Note over H: Bộ đếm guard.rs chạy nền 24/24
    H->>T: Đến giờ hỏi bài: mở /tv/<id> toàn màn hình trên TV
    T->>H: Bé dùng remote TV chọn đáp án (POST /tv-api/<id>/answer)
    alt Trả lời đúng
        H-->>T: Hiện chúc mừng 🎉 & tự bấm Back quay lại xem tiếp
    else Trả lời sai
        H-->>T: Hiện màn hình đỏ khóa phạt (+1 phút), hết phạt ra câu mới
    end
    H->>T: Hết 15 phút: Hiện màn hình đỏ đếm ngược (hoặc tắt TV)
```

---

## Kiến trúc dự án

| Thành phần | Vai trò |
|---|---|
| `core/` | Lõi Rust `tivi-core`: `samsung.rs` (REST 8001, WSS 8002), `lg.rs` (SSAP WSS 3001 / WS 3000), `xiaomi.rs` (HTTP 6095), `ws.rs` (WebSocket TLS tự ký), `net.rs` (HTTP, SSDP, dò cổng, Wake-on-LAN), `lib.rs` (quản lý TV & kết nối). |
| `hub/` | Bộ trung tâm Axum 24/24: phục vụ giao diện web `ui/`, xác thực PIN 6 số, và động cơ hẹn giờ + khóa + sinh bài tập (`guard.rs`). Xem thêm [hub/README.md](hub/README.md). |
| `ui/` | Giao diện HTML/JS thuần (không cần bước build): `index.html` + `app.js` cho điện thoại phụ huynh, `tv.html` cho màn hình khóa & bài tập toàn màn hình trên TV. |
| `src-tauri/` | Vỏ app Tauri v2 dùng chung `core/` và `ui/`. |
| `.github/workflows/ci.yml` | GitHub Actions tự kiểm tra `cargo fmt`, `node --check`, `cargo test` và biên dịch chéo `remote-tivi-hub` cho Android/Linux/Windows. |

---

## Tính năng chính

### 1. Điều khiển Smart TV qua mạng nội bộ
- **Đa hãng TV**: Samsung Tizen, LG webOS (cả đời mới WSS 3001 và đời cũ WS 3000), Xiaomi/Redmi (MIUI TV / PatchWall cổng 6095).
- **Đầy đủ phím cơ bản & media**: D-pad, OK, Quay lại, Trang chủ, Menu, Âm lượng, Kênh, Tắt tiếng, Nguồn vào, cùng cụm media (`Tua lại`, `Phát`, `Tạm dừng`, `Tua tới`).
- **Tiện ích mở rộng**:
  - **LG webOS**: đọc & chuyển trực tiếp nguồn vào HDMI (`inputs` / `switch_input`), nhập văn bản từ xa (`send_text`), gửi thông báo nổi lên màn hình TV (`notify`).
  - **Samsung & mọi hãng**: tự thêm ứng dụng thủ công theo mã app (`add_app` / `remove_app`), lấy cả `ethMac` và `wifiMac` cho Wake-on-LAN.
- **Tìm TV linh hoạt**: kết hợp **SSDP multicast** với quét dải `/24`, kèm chế độ **Nhập IP** thủ công (hữu ích khi chạy trong container NAT hoặc khác dải mạng).

### 2. Hẹn giờ xem TV, Khóa đếm ngược & Giải bài tập
- **Hẹn giờ xem TV**: tùy chỉnh thời gian xem (ví dụ 15 phút), thời gian khóa sau khi hết giờ (ví dụ 15 phút) và nội dung thông báo phụ huynh tự ghi.
- **3 chế độ thực thi khi khóa / hỏi bài**:
  1. **Hiện màn hình khóa & bài tập trên TV** *(mặc định)*: tự mở trình duyệt tích hợp của TV tới `/tv/<id>` (LG webOS `system.launcher/open`, Samsung Tizen `ed.apps.launch`), tự đẩy lại màn hình khóa sau mỗi 15 giây nếu bé thoát ra.
  2. **Tắt TV**: tự tắt nguồn nếu TV đang bật và kiểm tra lại mỗi 15 giây.
  3. **Tạm dừng & tắt tiếng**: gửi lệnh `pause` + `mute`.
- **Màn hình TV toàn màn hình (`/tv/<id>`)**:
  - Giao diện nền đỏ lớn khi hết giờ (`😴`, thông báo, đồng hồ đếm ngược, nút **Con nghỉ, tắt tivi** và **Bố mẹ**).
  - Giao diện nền xanh đậm khi làm bài tập (`🧠`, câu hỏi lớn + 4 nút đáp án lưới 2×2), điều khiển trực tiếp bằng **phím mũi tên + OK trên remote TV thật**.
  - Bàn phím số 6 ký tự ngay trên TV để phụ huynh nhập PIN mở khóa bất cứ lúc nào.
- **Ngân hàng & bộ sinh bài tập (Lớp 1 → Lớp 5)**:
  - **Toán**: sinh phép tính ngẫu nhiên phù hợp chương trình từng lớp (cộng/trừ, nhân/chia, trung bình cộng, đổi đơn vị, phần trăm, vận tốc, diện tích...).
  - **Tiếng Việt**: chính tả, từ đồng nghĩa/trái nghĩa, từ loại, thành ngữ/tục ngữ.
  - **Tiếng Anh**: từ vựng, ngữ pháp cơ bản theo từng lớp.
  - **Tổng hợp**: trộn ngẫu nhiên cả 3 môn.
  - Chu kỳ hỏi tùy chỉnh (mặc định mỗi 5 phút); trả lời đúng được xem tiếp phần thời gian còn lại, trả lời sai bị khóa phạt thêm thời gian (mặc định 1 phút) rồi ra câu mới.

### 3. Bảo mật bộ trung tâm (`hub/`)
- Mã PIN 6 số sinh ngẫu nhiên, lưu phiên bằng băm SHA-256 (không lưu token gốc), so sánh mã băm theo thời gian hằng (`constant-time`).
- Khóa tạm 1 phút sau 5 lần nhập sai PIN trên cùng IP, giới hạn tối đa 256 IP trong bảng theo dõi.
- Hỗ trợ nút **Đăng xuất** trên trình duyệt (chỉ hủy phiên hiện tại) và cờ `--doi-pin` (đổi PIN mới và đăng xuất mọi thiết bị).
- File dữ liệu (`tivi.json`, `hub.json`, `guard.json`) được ghi an toàn qua file tạm với quyền `0600` (chỉ chủ máy đọc được).

---

## Cài đặt & Chạy thử

### 1. Chạy bộ trung tâm (`remote-tivi-hub`)
```bash
cargo run -p remote-tivi-hub -- --cong 8770 --dia-chi http://<IP-LAN-MAY-CHU>:8770
```
Các tùy chọn dòng lệnh:
- `--cong <số>`: cổng HTTP (mặc định `8770`).
- `--dia-chi <url>`: địa chỉ công khai trong LAN để TV mở `/tv/<id>` (bắt buộc truyền IP LAN thật của host nếu chạy trong container NAT).
- `--du-lieu <thư mục>`: nơi lưu `tivi.json`, `hub.json`, `guard.json` (mặc định `~/.remote-tivi`).
- `--doi-pin`: tạo mã PIN 6 số ngẫu nhiên mới và đăng xuất mọi thiết bị.
- `--dat-pin <6-số>`: đặt mã PIN 6 số theo ý muốn và đăng xuất mọi thiết bị.

### Cách thay đổi mã PIN
1. **Ngay trên trình duyệt web** *(nhanh nhất)*:
   - Mở giao diện Remote Tivi → kéo xuống cuối bấm **Đổi mã PIN** → nhập mã PIN hiện tại → nhập mã PIN 6 số mới (hoặc để trống để tự sinh ngẫu nhiên).
   - Thiết bị đang thao tác vẫn giữ đăng nhập, các thiết bị khác tự động bị đăng xuất.
2. **Bằng dòng lệnh (trên máy chạy trực tiếp)**:
   ```bash
   # Dừng remote-tivi-hub đang chạy trước, rồi đặt PIN mới (ví dụ 246810) hoặc dùng --doi-pin để tự sinh:
   remote-tivi-hub --dat-pin 246810
   ```
3. **Trong container Droidspaces `debian`**:
   ```bash
   # Dừng service, đổi PIN (thay 246810 bằng 6 số bạn muốn, hoặc dùng --doi-pin), rồi bật lại:
   sudo droidspaces --name=debian run -- bash -lc '
     systemctl stop remote-tivi-hub.service
     su - duong -c "timeout 2 /usr/local/bin/remote-tivi-hub --cong 8770 --du-lieu /home/duong/.remote-tivi --dat-pin 246810 || true"
     systemctl start remote-tivi-hub.service
     journalctl -u remote-tivi-hub.service -n 6 --no-pager
   '
   ```

### 2. Kiểm thử
```bash
cargo fmt --check
node --check ui/app.js
cargo test -p tivi-core -p remote-tivi-hub
```

Chạy thử giao diện với tivi giả lập (mở 2 terminal):
```bash
cargo run -p tivi-core --example tivi_gia -- /tmp/tivi-thu.json
REMOTE_TIVI_FILE=/tmp/tivi-thu.json cargo run -p remote-tivi
```

### 3. Dựng file chạy đa nền tảng (`hub/ban-chay/`)
Cần Docker:
```bash
./hub/dung-ban-chay.sh
```
Hoặc push tag `v*` lên GitHub để workflow `.github/workflows/ci.yml` tự build và tải artifact (`remote-tivi-hub-android`, `remote-tivi-hub-linux`, `remote-tivi-hub.exe`).

### 4. Chạy bản app Tauri (macOS / Android / iOS)
```bash
npm install
npx tauri dev       # chạy thử trên máy
npx tauri build     # đóng gói ứng dụng
```

---

## Lưu ý khi sử dụng với TV thật
- **Không cần cài thêm app trên TV**. Chỉ cần nối TV cùng mạng Wi-Fi/LAN với máy chạy `remote-tivi-hub`.
- **Samsung (Tizen)**: lần đầu bấm phím, chọn **Cho phép (Allow)** cho *"Remote Tivi"* trên TV. Một số dòng Samsung 2022+ có thể bỏ qua tham số URL khi mở trình duyệt; khi đó hãy chọn chế độ **Tắt TV** trong Cài đặt hẹn giờ.
- **LG (webOS)**: lần đầu bấm phím, chọn **Cho phép** trên TV. Hỗ trợ tốt cả mở URL toàn màn hình (`/tv/<id>`), thông báo nổi (`createToast`), đổi nguồn HDMI và nhập chữ.
- **Xiaomi / Redmi**: chỉ hỗ trợ bản **MIUI TV / PatchWall** (nội địa, cổng `6095`); bản Android TV / Google TV quốc tế cần giao thức khác.
- **Chạy trong container NAT** (ví dụ Droidspaces): mở port-forward `8770:8770/tcp`, truyền `--dia-chi http://<IP-LAN-HOST>:8770`, và thêm TV bằng nút **Nhập IP** thay vì quét tự động `/24`.
