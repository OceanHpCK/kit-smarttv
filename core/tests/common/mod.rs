//! Tivi giả lập nói đúng giao thức thật, dùng cho bài kiểm tra và `examples/tivi_gia.rs`.
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tivi_core::Ports;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::Message;

pub struct Fake {
    pub ports: Ports,
    /// Mọi lệnh tivi nhận được, theo thứ tự.
    pub log: Mutex<Vec<String>>,
    pub uid: Mutex<String>,
    pub xiaomi_mac: Mutex<String>,
    pub refuse: AtomicBool,
    /// Khóa LG đang được tivi chấp nhận, và trạng thái nguồn LG báo về.
    pub lg_key: Mutex<String>,
    pub lg_power: Mutex<String>,
    /// Ứng dụng LG báo là đang mở.
    pub lg_app: Mutex<String>,
    pub samsung_power: Mutex<String>,
    pub hangup: Notify,
    pub verbose: bool,
}

impl Fake {
    fn add(&self, line: String) {
        if self.verbose {
            println!("{line}");
        }
        self.log.lock().unwrap().push(line);
    }

    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.log.lock().unwrap())
    }

    /// Chờ tới khi tivi nhận đủ `n` lệnh rồi trả về và xóa nhật ký.
    pub async fn wait(&self, n: usize) -> Vec<String> {
        for _ in 0..200 {
            if self.log.lock().unwrap().len() >= n {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        self.take()
    }

    pub async fn start(verbose: bool) -> Arc<Fake> {
        let bind = || TcpListener::bind("127.0.0.1:0");
        let (rest, ws, xiaomi) = (bind().await.unwrap(), bind().await.unwrap(), bind().await.unwrap());
        let (lg_tls, lg) = (bind().await.unwrap(), bind().await.unwrap());
        let port = |l: &TcpListener| l.local_addr().unwrap().port();
        let fake = Arc::new(Fake {
            ports: Ports {
                rest: port(&rest),
                ws: port(&ws),
                xiaomi: port(&xiaomi),
                lg_tls: port(&lg_tls),
                lg: port(&lg),
            },
            log: Mutex::default(),
            uid: Mutex::new("uuid:gia".into()),
            xiaomi_mac: Mutex::new("AA:BB:CC:00:11:22".into()),
            refuse: AtomicBool::new(false),
            lg_key: Mutex::new("khoa1".into()),
            lg_power: Mutex::new("Active".into()),
            lg_app: Mutex::new("youtube.leanback.v4".into()),
            samsung_power: Mutex::new("on".into()),
            hangup: Notify::new(),
            verbose,
        });
        tokio::spawn(http(rest, fake.clone(), Fake::samsung));
        tokio::spawn(http(xiaomi, fake.clone(), Fake::xiaomi));
        tokio::spawn(websocket(ws, fake.clone()));
        tokio::spawn(lg_listen(lg_tls, fake.clone(), true));
        tokio::spawn(lg_listen(lg, fake.clone(), false));
        fake
    }

    fn samsung(&self, method: &str, path: &str) -> Option<Value> {
        if path == "/api/v2/" {
            return Some(json!({"device": {
                "duid": *self.uid.lock().unwrap(), "name": "85&quot; Mini LED (giả lập)",
                "PowerState": *self.samsung_power.lock().unwrap(), "wifiMac": "02:00:00:00:00:01", "type": "Samsung SmartTV"}}));
        }
        let app = path.strip_prefix("/api/v2/applications/")?;
        if method == "POST" {
            self.add(format!("samsung mở {app}"));
            return Some(json!(true));
        }
        ["111299001912", "3201907018807"].contains(&app).then(|| json!({"id": app}))
    }

    fn xiaomi(&self, _: &str, path: &str) -> Option<Value> {
        let data = if path == "/request?action=isalive" {
            json!({"devicename": "Redmi (giả lập)"})
        } else if path == "/controller?action=getsysteminfo" {
            json!({"wifimac": *self.xiaomi_mac.lock().unwrap()})
        } else if path.starts_with("/controller?action=getinstalledapp") {
            let list = json!({"AppInfo": [
                {"PackageName": "com.vtv", "AppName": "VTV Go"},
                {"PackageName": "com.fpt.play", "AppName": "FPT Play"},
                {"PackageName": "xấu&x", "AppName": "x"}]});
            json!(list.to_string())
        } else {
            self.add(format!("xiaomi {}", path.strip_prefix("/controller?action=")?));
            Value::Null
        };
        Some(json!({"status": 0, "msg": "success", "data": data}))
    }
}

type Route = fn(&Fake, &str, &str) -> Option<Value>;

async fn http(listener: TcpListener, fake: Arc<Fake>, route: Route) {
    while let Ok((mut tcp, _)) = listener.accept().await {
        let fake = fake.clone();
        tokio::spawn(async move {
            let mut req = Vec::new();
            while !req.ends_with(b"\r\n\r\n") {
                match tcp.read_u8().await {
                    Ok(b) => req.push(b),
                    Err(_) => return,
                }
            }
            let req = String::from_utf8_lossy(&req).into_owned();
            let mut first = req.split(' ');
            let (method, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
            let (code, body) = match route(&fake, method, path) {
                Some(v) => ("200 OK", v.to_string()),
                None => ("404 Not Found", "{}".into()),
            };
            let head = format!("HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = tcp.write_all((head + &body).as_bytes()).await;
        });
    }
}

fn tls_acceptor() -> tokio_rustls::TlsAcceptor {
    let cert = rcgen::generate_simple_self_signed(vec!["tivi".into()]).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let config = tokio_rustls::rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            tokio_rustls::rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into()),
        )
        .unwrap();
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

async fn websocket(listener: TcpListener, fake: Arc<Fake>) {
    let tls = tls_acceptor();
    while let Ok((tcp, _)) = listener.accept().await {
        let (tls, fake) = (tls.clone(), fake.clone());
        tokio::spawn(async move {
            let Ok(stream) = tls.accept(tcp).await else { return };
            let mut query = String::new();
            #[allow(clippy::result_large_err)]
            let see = |req: &Request, res: Response| {
                query = req.uri().query().unwrap_or("").to_owned();
                Ok(res)
            };
            let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(stream, see).await else { return };
            let token = query.split('&').find_map(|p| p.strip_prefix("token=")).unwrap_or("không");
            fake.add(format!("samsung kết nối, token {token}"));
            let _ = ws.send(Message::text(r#"{"event":"ms.remote.touchDisable"}"#)).await;
            if fake.refuse.load(Ordering::Relaxed) {
                let _ = ws.send(Message::text(r#"{"event":"ms.channel.unauthorized"}"#)).await;
                return;
            }
            let _ = ws.send(Message::text(r#"{"event":"ms.channel.connect","data":{"token":"tk1"}}"#)).await;
            loop {
                tokio::select! {
                    _ = fake.hangup.notified() => return,
                    msg = ws.next() => match msg {
                        Some(Ok(Message::Text(t))) => {
                            let v: Value = serde_json::from_str(&t).unwrap();
                            fake.add(format!("samsung {}", v["params"]["DataOfCmd"].as_str().unwrap()));
                        }
                        Some(Ok(_)) => {}
                        _ => return,
                    }
                }
            }
        });
    }
}

async fn lg_listen(listener: TcpListener, fake: Arc<Fake>, secure: bool) {
    let tls = tls_acceptor();
    while let Ok((tcp, _)) = listener.accept().await {
        let (tls, fake) = (tls.clone(), fake.clone());
        tokio::spawn(async move {
            if secure {
                let Ok(io) = tls.accept(tcp).await else { return };
                lg_session(io, fake, true).await;
            } else {
                lg_session(tcp, fake, false).await;
            }
        });
    }
}

async fn lg_session(io: impl AsyncRead + AsyncWrite + Unpin, fake: Arc<Fake>, secure: bool) {
    let mut path = String::new();
    #[allow(clippy::result_large_err)]
    let see = |req: &Request, res: Response| {
        path = req.uri().path().to_owned();
        Ok(res)
    };
    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(io, see).await else { return };
    let mut registered = false;
    loop {
        let text = tokio::select! {
            _ = fake.hangup.notified() => return,
            msg = ws.next() => match msg {
                Some(Ok(Message::Text(t))) => t,
                Some(Ok(_)) => continue,
                _ => return,
            }
        };
        if path == "/pointer" {
            fake.add(format!("lg {}", text.trim().replace("type:button\nname:", "")));
            continue;
        }
        let msg: Value = serde_json::from_str(&text).unwrap();
        let (uri, payload) = (msg["uri"].as_str().unwrap_or(""), &msg["payload"]);
        let mut send = async |kind: &str, body: Value| {
            let error = body["error"].clone();
            let out = json!({"type": kind, "id": msg["id"], "payload": body, "error": error});
            let _ = ws.send(Message::text(out.to_string())).await;
        };
        match (msg["type"].as_str().unwrap(), uri) {
            ("hello", _) => send("hello", json!({"deviceOS": "webOS", "deviceUUID": *fake.uid.lock().unwrap()})).await,
            ("register", _) if text.contains("signature") => {
                send("error", json!({"error": "403 Pairing rejected: blacklisted certificate detected"})).await;
            }
            ("register", _) => {
                let key = fake.lg_key.lock().unwrap().clone();
                if payload["client-key"] != key.as_str() {
                    fake.add("lg hỏi Cho phép".into());
                    send("response", json!({"pairingType": "PROMPT", "returnValue": true})).await;
                    if fake.refuse.load(Ordering::Relaxed) {
                        send("error", json!({"error": "403 User denied access"})).await;
                        continue;
                    }
                }
                registered = true;
                send("registered", json!({"client-key": key})).await;
            }
            (_, "ssap://system/getSystemInfo") => send("response", json!({"modelName": "OLED55 (giả lập)"})).await,
            _ if !registered => send("error", json!({"error": "401 insufficient permissions"})).await,
            (_, "ssap://com.webos.service.connectionmanager/getinfo") => {
                let info = json!({"wiredInfo": {"macAddress": "A8:23:FE:00:00:01"},
                                  "wifiInfo": {"macAddress": "A8:23:FE:00:00:02"}});
                send("response", info).await;
            }
            (_, "ssap://com.webos.service.networkinput/getPointerInputSocket") => {
                let (scheme, port) = if secure { ("wss", fake.ports.lg_tls) } else { ("ws", fake.ports.lg) };
                // Địa chỉ cố ý sai: app phải luôn nối tới IP của chính tivi
                send("response", json!({"socketPath": format!("{scheme}://192.0.2.1:{port}/pointer")})).await;
            }
            (_, "ssap://com.webos.service.tvpower/power/getPowerState") => {
                send("response", json!({"state": *fake.lg_power.lock().unwrap()})).await;
            }
            (_, "ssap://com.webos.applicationManager/listLaunchPoints") => {
                let apps =
                    json!([{"id": "youtube.leanback.v4", "title": "YouTube"}, {"id": "netflix", "title": "Netflix"}]);
                send("response", json!({"launchPoints": apps})).await;
            }
            (_, "ssap://com.webos.applicationManager/launch") => {
                fake.add(format!("lg mở {}", payload["id"].as_str().unwrap()));
                send("response", json!({"returnValue": true})).await;
            }
            (_, "ssap://tv/getExternalInputList") => {
                let devices = json!([
                    {"id": "HDMI_1", "label": "HDMI 1"},
                    {"id": "HDMI_2", "label": "PS5"}
                ]);
                send("response", json!({"devices": devices})).await;
            }
            (_, "ssap://tv/switchInput") => {
                fake.add(format!("lg nguồn {}", payload["inputId"].as_str().unwrap()));
                send("response", json!({"returnValue": true})).await;
            }
            (_, "ssap://com.webos.service.ime/insertText") => {
                fake.add(format!("lg chữ {}", payload["text"].as_str().unwrap()));
                send("response", json!({"returnValue": true})).await;
            }
            (_, "ssap://system.notifications/createToast") => {
                fake.add(format!("lg toast {}", payload["message"].as_str().unwrap_or("")));
                send("response", json!({"returnValue": true})).await;
            }
            (_, "ssap://system.launcher/open") => {
                fake.add(format!("lg open {}", payload["target"].as_str().unwrap_or("")));
                *fake.lg_app.lock().unwrap() = "com.webos.app.browser".into();
                send("response", json!({"returnValue": true})).await;
            }
            (_, "ssap://com.webos.applicationManager/getForegroundAppInfo") => {
                send("response", json!({"appId": *fake.lg_app.lock().unwrap(), "returnValue": true})).await;
            }
            (_, "ssap://audio/getVolume") => {
                send("response", json!({"volumeStatus": {"volume": 24, "muteStatus": false}, "returnValue": true}))
                    .await;
            }
            (_, "ssap://audio/setVolume") => {
                fake.add(format!("lg vol {}", payload["volume"].as_u64().unwrap_or(0)));
                send("response", json!({"returnValue": true})).await;
            }
            (_, "ssap://audio/setMute") => {
                fake.add(format!("lg mute {}", payload["mute"].as_bool().unwrap_or(false)));
                send("response", json!({"returnValue": true})).await;
            }
            (_, "ssap://system/turnOff") => {
                fake.add("lg tắt".into());
                *fake.lg_power.lock().unwrap() = "Active Standby".into();
                return;
            }
            _ => send("error", json!({"error": "404 no such service or method"})).await,
        }
    }
}
