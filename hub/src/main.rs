use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use remote_tivi_hub::{serve, Hub};
use tivi_core::Remote;

const HELP: &str = "Bộ trung tâm Remote Tivi: điều khiển tivi Samsung, LG, Xiaomi từ trình duyệt điện thoại.

  remote-tivi-hub                chạy, in địa chỉ và mã PIN
  remote-tivi-hub --doi-pin      tạo mã PIN mới, đăng xuất mọi điện thoại, rồi chạy

  --cong <số>        cổng web, mặc định 8770
  --dia-chi <url>    địa chỉ để TV mở màn hình khóa (mặc định http://<IP>:<cổng>)
  --du-lieu <thư mục>  nơi lưu tivi và mã PIN, mặc định ~/.remote-tivi";

struct Options {
    port: u16,
    dir: PathBuf,
    public_url: Option<String>,
    new_pin: bool,
}

fn options() -> Result<Options, String> {
    let home = std::env::home_dir().unwrap_or_default();
    let mut o = Options { port: 8770, dir: home.join(".remote-tivi"), public_url: None, new_pin: false };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("Thiếu giá trị sau {arg}"));
        match arg.as_str() {
            "--cong" => o.port = value()?.parse().map_err(|_| "Cổng phải là số từ 1 đến 65535.")?,
            "--dia-chi" => o.public_url = Some(value()?),
            "--du-lieu" => o.dir = value()?.into(),
            "--doi-pin" => o.new_pin = true,
            _ => return Err(HELP.into()),
        }
    }
    Ok(o)
}

async fn run() -> Result<(), String> {
    let o = options()?;
    // Giữ cổng trước: nếu bộ trung tâm đang chạy thì dừng ở đây, không đụng file cấu hình của nó
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", o.port))
        .await
        .map_err(|e| format!("Không mở được cổng {}: {e}. Có thể bộ trung tâm đang chạy rồi.", o.port))?;
    let hub = Hub::open(&o.dir, Remote::open(o.dir.join("tivi.json"))?)?;
    if o.new_pin {
        hub.reset_pin()?;
    }
    let ip = tivi_core::local_ip().await.map_or_else(|| "<IP của máy này>".into(), |ip| ip.to_string());
    if let Some(url) = o.public_url {
        hub.set_public_url(url);
    } else if hub.public_url().is_empty() && !ip.starts_with('<') {
        hub.set_public_url(format!("http://{ip}:{}", o.port));
    }
    println!("Mở trên điện thoại (cùng Wi-Fi):  http://{ip}:{}", o.port);
    println!("Mã PIN:  {}", hub.pin());
    println!("Dữ liệu: {}\n\nCtrl+C để dừng.", o.dir.display());
    serve(listener, Arc::new(hub)).await.map_err(|e| e.to_string())
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
