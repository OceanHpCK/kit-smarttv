mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use common::Fake;
use tivi_core::{Brand, Found, Ports, Remote};

fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tivi-core-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("tivi.json")
}

/// Một tivi giả lập đã được thêm vào danh sách.
async fn with(brand: Brand) -> (Arc<Fake>, Remote, String, PathBuf) {
    let fake = Fake::start(false).await;
    let mut ports = fake.ports;
    if brand != Brand::Samsung {
        ports.rest = 1; // không có tivi Samsung ở địa chỉ này
    }
    if brand == Brand::Lg {
        ports.xiaomi = 1;
    }
    let path = temp();
    let remote = Remote::with_ports(&path, ports).unwrap();
    assert_eq!(remote.add_ip("127.0.0.1").await, Ok(Found { found: 1, added: 1, moved: 0 }));
    let id = remote.list().await[0].id.clone();
    (fake, remote, id, path)
}

#[tokio::test]
async fn samsung_keys_reuse_one_connection() {
    let (fake, remote, id, path) = with(Brand::Samsung).await;
    let tv = remote.list().await.remove(0);
    assert_eq!((tv.name.as_str(), tv.online, tv.paired), ("85\" Mini LED (giả lập)", true, false));
    assert_eq!(tv.power.as_deref(), Some("on"));
    for k in ["volup", "ok", "back"] {
        remote.key(&id, k).await.unwrap();
    }
    assert_eq!(
        fake.wait(4).await,
        ["samsung kết nối, token không", "samsung KEY_VOLUP", "samsung KEY_ENTER", "samsung KEY_RETURN"]
    );
    assert!(remote.list().await[0].paired);

    // Mở lại app: danh sách và token còn nguyên
    let again = Remote::with_ports(&path, fake.ports).unwrap();
    again.key(&id, "up").await.unwrap();
    assert_eq!(fake.wait(2).await, ["samsung kết nối, token tk1", "samsung KEY_UP"]);
}

#[tokio::test]
async fn samsung_reconnects_after_drop() {
    let (fake, remote, id, _) = with(Brand::Samsung).await;
    remote.key(&id, "up").await.unwrap();
    // Chờ tivi đọc xong phím rồi mới ngắt, nếu không phím có thể mất ở phía tivi giả lập
    assert_eq!(fake.wait(2).await, ["samsung kết nối, token không", "samsung KEY_UP"]);
    fake.hangup.notify_one();
    tokio::time::sleep(Duration::from_millis(200)).await;
    remote.key(&id, "down").await.unwrap();
    remote.reset();
    remote.key(&id, "left").await.unwrap();
    assert_eq!(
        fake.wait(4).await,
        ["samsung kết nối, token tk1", "samsung KEY_DOWN", "samsung kết nối, token tk1", "samsung KEY_LEFT"]
    );
}

#[tokio::test]
async fn samsung_refused() {
    let (fake, remote, id, _) = with(Brand::Samsung).await;
    fake.refuse.store(true, Ordering::Relaxed);
    assert!(remote.key(&id, "ok").await.unwrap_err().contains("Cho phép"));
}

#[tokio::test]
async fn never_talks_to_a_different_device() {
    let (fake, remote, id, _) = with(Brand::Samsung).await;
    *fake.uid.lock().unwrap() = "uuid:may-khac".into();
    assert!(remote.key(&id, "ok").await.is_err());
    assert!(remote.launch(&id, "111299001912").await.is_err());
    assert!(remote.apps(&id).await.is_err());
    assert!(!remote.list().await[0].online);
    assert!(fake.take().is_empty());

    let (fake, remote, id, _) = with(Brand::Xiaomi).await;
    *fake.xiaomi_mac.lock().unwrap() = "aa:bb:cc:00:11:99".into();
    assert!(remote.key(&id, "ok").await.is_err());
    assert!(fake.take().is_empty());
}

#[tokio::test]
async fn samsung_apps_and_power() {
    let (fake, remote, id, _) = with(Brand::Samsung).await;
    let names: Vec<_> = remote.apps(&id).await.unwrap().into_iter().map(|a| a.name).collect();
    assert_eq!(names, ["YouTube", "Netflix"]);
    remote.launch(&id, "111299001912").await.unwrap();
    assert!(remote.launch(&id, "../x").await.is_err());
    remote.add_app(&id, "custom.tv.app", "My App").unwrap();
    assert!(remote.add_app(&id, "bad&id", "Bad").is_err());
    remote.launch(&id, "custom.tv.app").await.unwrap();
    remote.key(&id, "play").await.unwrap();
    remote.remove_app(&id, "custom.tv.app").unwrap();
    assert!(remote.launch(&id, "custom.tv.app").await.is_err());
    remote.power(&id).await.unwrap();
    assert_eq!(
        fake.wait(5).await,
        [
            "samsung mở 111299001912",
            "samsung mở custom.tv.app",
            "samsung kết nối, token không",
            "samsung KEY_PLAY",
            "samsung KEY_POWER"
        ]
    );
}

#[tokio::test]
async fn xiaomi() {
    let (fake, remote, id, _) = with(Brand::Xiaomi).await;
    remote.key(&id, "ok").await.unwrap();
    assert!(remote.key(&id, "mute").await.is_err());
    let apps = remote.apps(&id).await.unwrap();
    assert_eq!(apps.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["com.vtv", "com.fpt.play"]);
    remote.launch(&id, "com.vtv").await.unwrap();
    assert!(remote.launch(&id, "a&b").await.is_err());
    remote.power(&id).await.unwrap();
    assert_eq!(
        fake.take(),
        [
            "xiaomi keyevent&keycode=enter",
            "xiaomi startapp&type=packagename&packagename=com.vtv",
            "xiaomi keyevent&keycode=power"
        ]
    );
}

#[tokio::test]
async fn finding_again_updates_the_same_tv() {
    let (fake, remote, id, path) = with(Brand::Samsung).await;
    remote.key(&id, "ok").await.unwrap();
    remote.rename(&id, "  Phòng   khách ").unwrap();
    let raw = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, raw.replace("127.0.0.1", "127.0.0.9")).unwrap();

    let remote = Remote::with_ports(&path, fake.ports).unwrap();
    assert_eq!(remote.add_ip("127.0.0.1").await, Ok(Found { found: 1, added: 0, moved: 1 }));
    let tv = remote.list().await.remove(0);
    assert_eq!((tv.id, tv.name.as_str(), tv.online, tv.paired), (id.clone(), "Phòng khách", true, true));
    assert!(remote.rename(&id, " ").is_err());
    remote.remove(&id).unwrap();
    assert!(remote.list().await.is_empty());
    assert!(remote.key(&id, "ok").await.is_err());
}

#[tokio::test]
async fn rejects_bad_addresses() {
    let remote = Remote::with_ports(temp(), Ports { rest: 1, ws: 1, xiaomi: 1, lg_tls: 1, lg: 1 }).unwrap();
    for bad in ["", "abc", "8.8.8.8", "192.168.1", "127.0.0.1"] {
        assert!(remote.add_ip(bad).await.is_err(), "{bad}");
    }
}

#[tokio::test]
async fn broken_file_is_not_overwritten() {
    let path = temp();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{hỏng").unwrap();
    assert!(Remote::open(&path).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{hỏng");
}

#[cfg(unix)]
#[tokio::test]
async fn token_file_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let (_, _, _, path) = with(Brand::Samsung).await;
    assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o600);
}

#[tokio::test]
async fn lg_pairs_once_then_sends_keys() {
    let (fake, remote, id, path) = with(Brand::Lg).await;
    let tv = remote.list().await.remove(0);
    assert_eq!((tv.name.as_str(), tv.online, tv.paired), ("LG OLED55 (giả lập)", true, false));
    assert!(remote.apps(&id).await.unwrap_err().contains("ghép nối"));
    assert!(fake.take().is_empty(), "xem trạng thái không được làm tivi hiện câu hỏi");

    for k in ["volup", "ok"] {
        remote.key(&id, k).await.unwrap();
    }
    assert_eq!(fake.wait(3).await, ["lg hỏi Cho phép", "lg VOLUMEUP", "lg ENTER"]);
    let tv = remote.list().await.remove(0);
    assert_eq!((tv.paired, tv.power.as_deref()), (true, Some("on")));
    assert!(remote.key(&id, "source").await.is_err());

    // Mở lại: dùng khóa đã lưu, không hỏi nữa. MAC hai mạng cũng đã được lưu
    assert!(std::fs::read_to_string(&path).unwrap().contains("a8:23:fe:00:00:01,a8:23:fe:00:00:02"));
    let again = Remote::with_ports(&path, fake.ports).unwrap();
    again.key(&id, "back").await.unwrap();
    assert_eq!(fake.wait(1).await, ["lg BACK"]);
}

#[tokio::test]
async fn lg_apps_and_power() {
    let (fake, remote, id, _) = with(Brand::Lg).await;
    remote.launch(&id, "netflix").await.unwrap();
    let names: Vec<_> = remote.apps(&id).await.unwrap().into_iter().map(|a| a.name).collect();
    assert_eq!(names, ["YouTube", "Netflix"]);
    let inputs: Vec<_> = remote.inputs(&id).await.unwrap().into_iter().map(|a| a.name).collect();
    assert_eq!(inputs, ["HDMI 1", "PS5"]);
    remote.switch_input(&id, "HDMI_2").await.unwrap();
    remote.send_text(&id, "phim hay").await.unwrap();
    assert!(remote.send_text(&id, "").await.is_err());
    assert_eq!(remote.power(&id).await.unwrap(), "Đã gửi lệnh nguồn");
    assert_eq!(
        fake.wait(5).await,
        ["lg hỏi Cho phép", "lg mở netflix", "lg nguồn HDMI_2", "lg chữ phim hay", "lg tắt"]
    );

    // Tivi chờ nhưng vẫn trả lời mạng: phải gửi tín hiệu bật, không tắt lần nữa
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(remote.list().await[0].power.as_deref(), Some("standby"));
    assert_eq!(remote.power(&id).await.unwrap(), "Đã gửi tín hiệu bật tivi");
    assert!(fake.take().is_empty());
}

#[tokio::test]
async fn lg_refused_reconnect_and_revoked() {
    let (fake, remote, id, _) = with(Brand::Lg).await;
    fake.refuse.store(true, Ordering::Relaxed);
    assert!(remote.key(&id, "ok").await.unwrap_err().contains("Cho phép"));
    fake.refuse.store(false, Ordering::Relaxed);
    remote.key(&id, "up").await.unwrap();
    assert_eq!(fake.wait(3).await, ["lg hỏi Cho phép", "lg hỏi Cho phép", "lg UP"]);

    fake.hangup.notify_waiters();
    tokio::time::sleep(Duration::from_millis(200)).await;
    remote.key(&id, "down").await.unwrap();
    assert_eq!(fake.wait(1).await, ["lg DOWN"]);

    // Người dùng gỡ quyền trên tivi: xem trạng thái chỉ được làm hiện câu hỏi tối đa một lần
    *fake.lg_key.lock().unwrap() = "khoa2".into();
    remote.reset();
    for _ in 0..3 {
        let tv = remote.list().await.remove(0);
        assert_eq!((tv.online, tv.paired), (true, false));
    }
    assert_eq!(fake.take(), ["lg hỏi Cho phép"]);
}

#[tokio::test]
async fn lg_old_model_and_wrong_device() {
    let fake = Fake::start(false).await;
    let ports = Ports { rest: 1, xiaomi: 1, lg_tls: 1, ..fake.ports }; // đời cũ chỉ có cổng không mã hóa
    let remote = Remote::with_ports(temp(), ports).unwrap();
    remote.add_ip("127.0.0.1").await.unwrap();
    let id = remote.list().await[0].id.clone();
    remote.key(&id, "home").await.unwrap();
    assert_eq!(fake.wait(2).await, ["lg hỏi Cho phép", "lg HOME"]);

    *fake.uid.lock().unwrap() = "may-khac".into();
    remote.reset();
    assert!(remote.key(&id, "ok").await.is_err());
    assert!(!remote.list().await[0].online);
    assert!(fake.take().is_empty());
}
