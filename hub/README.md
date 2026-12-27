# Bộ trung tâm Remote Tivi

Một file chạy duy nhất, bật 24/24 ở nhà. iPhone hoặc Android mở trang web của nó để điều khiển tivi
Samsung, LG, Xiaomi/Redmi trong cùng mạng. Mỗi nhà chạy một bộ riêng.

| Máy | File trong `ban-chay/` |
|---|---|
| Điện thoại Android 64-bit (Termux) | `remote-tivi-hub-android` |
| Mini PC Linux (x86-64) | `remote-tivi-hub-linux` |
| Mini PC Windows (x86-64) | `remote-tivi-hub.exe` |

Dựng lại các file này: `./dung-ban-chay.sh` (cần Docker). Chạy thử trên Mac: `cargo run -p remote-tivi-hub`.

## Điện thoại Android (nhà có LG)

1. Cài **Termux** và **Termux:Boot**, cả hai từ F-Droid (không dùng bản Play Store, hai app phải cùng nguồn).
   Mở Termux:Boot một lần để máy cho phép tự chạy.
2. Trên Mac, trong thư mục `hub`, chia sẻ file cho điện thoại cùng Wi-Fi (Ctrl+C khi tải xong):

       python3 -m http.server 8080 -d ban-chay

3. Trên điện thoại, mở Termux, thay `<IP Mac>` rồi chạy:

       curl -o ~/remote-tivi-hub http://<IP Mac>:8080/remote-tivi-hub-android
       chmod +x ~/remote-tivi-hub
       termux-wake-lock
       ~/remote-tivi-hub

   Màn hình hiện địa chỉ và mã PIN.
4. Tự chạy khi khởi động máy:

       mkdir -p ~/.termux/boot
       printf '#!/data/data/com.termux/files/usr/bin/sh\ntermux-wake-lock\nwhile true; do ~/remote-tivi-hub; sleep 5; done\n' > ~/.termux/boot/remote-tivi
       chmod +x ~/.termux/boot/remote-tivi

5. Trong Cài đặt Android: đặt pin của Termux và Termux:Boot thành **Không hạn chế**. Máy Xiaomi, Oppo, Vivo cần
   bật thêm **Tự khởi chạy**. Khởi động lại máy để kiểm tra.

Cắm sạc liên tục thì giới hạn sạc khoảng 80% nếu máy hỗ trợ, và để nơi thoáng.

## Mini PC Linux (nhà có Redmi)

    install -Dm755 remote-tivi-hub-linux ~/.local/bin/remote-tivi-hub
    mkdir -p ~/.config/systemd/user
    printf '[Unit]\nDescription=Remote Tivi\n[Service]\nExecStart=%%h/.local/bin/remote-tivi-hub\nRestart=always\nRestartSec=5\n[Install]\nWantedBy=default.target\n' > ~/.config/systemd/user/remote-tivi.service
    systemctl --user enable --now remote-tivi
    loginctl enable-linger
    journalctl --user -u remote-tivi      # xem địa chỉ và mã PIN

Có tường lửa thì mở cổng, ví dụ `sudo ufw allow 8770/tcp`.

## Mini PC Windows

1. Chép `remote-tivi-hub.exe` vào một thư mục cố định rồi chạy. Tường lửa hỏi thì chỉ cho phép **Mạng riêng tư**.
2. Tự chạy khi đăng nhập: bấm Win+R, gõ `shell:startup`, đặt lối tắt của file vào thư mục đó.

## Trên iPhone

1. Nối cùng Wi-Fi, mở địa chỉ đã in ra bằng Safari, nhập mã PIN.
2. **Tìm tivi**, bấm một phím bất kỳ. Samsung và LG hỏi thì chọn **Cho phép** trên tivi.
3. Chia sẻ → **Thêm vào MH chính**. Biểu tượng này có thể hỏi mã PIN thêm một lần.

Đặt IP cố định cho máy chạy bộ trung tâm trong router, để địa chỉ không đổi.

## Bảo mật

- `--doi-pin` tạo mã PIN mới và đăng xuất mọi điện thoại (dừng bộ trung tâm đang chạy trước).
- Dữ liệu ở `~/.remote-tivi/`: `hub.json` (mã PIN), `tivi.json` (khóa tivi), `guard.json` (luật giờ xem, token Telegram). Không chia sẻ.
- Trang chạy HTTP trong mạng nhà. Không mở cổng 8770 ra Internet; muốn dùng từ xa thì cài Tailscale.

## Đã thử tới đâu

- 52 bài kiểm tra với tivi giả lập, trên macOS. **Chưa thử với tivi thật, Termux thật hay Windows thật.**
- LG: ghép nối không kèm chữ ký thử nghiệm mà nhiều thư viện dùng, vì webOS 26 từ chối (home-assistant/core 172703).
  Nếu tivi LG đời cũ không nhận kiểu ghép nối này thì cần xem lại `core/src/lg.rs`.
- LG chưa có fallback ghép nối nếu webOS đời cũ từ chối manifest không kèm chữ ký. Đã bổ sung chọn nguồn vào HDMI, nhập chữ và phím media (`rewind`, `play`, `pause`, `ff`). Bật LG từ xa cần bật mục "Bật TV bằng Wi-Fi/LAN" trong cài đặt tivi.
- Trình duyệt có nút **Đăng xuất** để hủy phiên hiện tại trên bộ trung tâm. So sánh mã PIN/phiên dùng `constant_time` của `ring` và giới hạn số IP lưu trong bảng khóa tạm thời.
