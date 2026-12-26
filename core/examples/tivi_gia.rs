//! Chạy tivi Samsung, Redmi và LG giả lập, ghi danh sách tivi cho app dùng thử:
//!   cargo run -p tivi-core --example tivi_gia -- /tmp/tivi-thu.json
//!   REMOTE_TIVI_FILE=/tmp/tivi-thu.json cargo run -p remote-tivi
#[path = "../tests/common/mod.rs"]
mod common;

#[tokio::main]
async fn main() {
    let path = std::env::args().nth(1).expect("thiếu đường dẫn file danh sách tivi");
    let fake = common::Fake::start(true).await;
    let ports = serde_json::to_value(fake.ports).unwrap();
    let tvs = serde_json::json!([
        {"id": "ss", "brand": "samsung", "name": "Samsung giả lập", "ip": "127.0.0.1", "uid": "uuid:gia", "ports": ports},
        {"id": "mi", "brand": "xiaomi", "name": "Redmi giả lập", "ip": "127.0.0.1", "uid": "mac:aa:bb:cc:00:11:22", "ports": ports},
        {"id": "lg", "brand": "lg", "name": "LG giả lập", "ip": "127.0.0.1", "uid": "lg:uuid:gia", "ports": ports}
    ]);
    std::fs::write(&path, tvs.to_string()).unwrap();
    println!("Tivi giả lập đang chạy, danh sách ở {path}");
    std::future::pending::<()>().await;
}
