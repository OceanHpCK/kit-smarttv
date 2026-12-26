//! WebSocket tới tivi, có hoặc không có TLS. Dùng chung cho Samsung và LG.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{client_async, WebSocketStream};

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

/// Kết nối đang mở. Một tác vụ nền luôn đọc, để trả lời ping và biết ngay khi tivi ngắt.
pub struct Socket {
    sink: SplitSink<WebSocketStream<Box<dyn Io>>, Message>,
    inbox: mpsc::Receiver<Value>,
    alive: Arc<AtomicBool>,
    reader: JoinHandle<()>,
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl Socket {
    pub async fn open(ip: Ipv4Addr, port: u16, tls: bool, path: &str) -> Option<Socket> {
        let connect = async {
            let tcp = timeout(Duration::from_millis(1500), TcpStream::connect((ip, port))).await.ok()?.ok()?;
            tcp.set_nodelay(true).ok()?;
            let io: Box<dyn Io> = if tls {
                let host = ServerName::IpAddress(IpAddr::V4(ip).into());
                Box::new(TlsConnector::from(tls_config()).connect(host, tcp).await.ok()?)
            } else {
                Box::new(tcp)
            };
            let scheme = if tls { "wss" } else { "ws" };
            client_async(format!("{scheme}://{ip}:{port}{path}"), io).await.ok()
        };
        let (ws, _) = timeout(Duration::from_secs(6), connect).await.ok()??;
        let (sink, mut stream) = ws.split();
        let (tx, inbox) = mpsc::channel(64);
        let alive = Arc::new(AtomicBool::new(true));
        let flag = alive.clone();
        let reader = tokio::spawn(async move {
            while let Some(Ok(msg)) = stream.next().await {
                if let Message::Text(text) = msg {
                    if let Ok(body) = serde_json::from_str(&text) {
                        let _ = tx.try_send(body); // đầy thì bỏ: tin tivi tự gửi không ai chờ
                    }
                }
            }
            flag.store(false, Ordering::Release);
        });
        Some(Socket { sink, inbox, alive, reader })
    }

    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// False nếu kết nối đã đứt.
    pub async fn send(&mut self, text: String) -> bool {
        self.alive() && matches!(timeout(Duration::from_secs(3), self.sink.send(Message::text(text))).await, Ok(Ok(())))
    }

    /// Tin JSON tiếp theo; None khi tivi đã ngắt.
    pub async fn recv(&mut self) -> Option<Value> {
        self.inbox.recv().await
    }

    /// Bỏ các tin cũ chưa đọc.
    pub fn drain(&mut self) {
        while self.inbox.try_recv().is_ok() {}
    }
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    // ring biên dịch chéo sang Android/iOS dễ hơn aws-lc; tivi không cần mã hóa hậu lượng tử
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .expect("ring hỗ trợ TLS 1.2 và 1.3")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(SelfSigned(provider)))
        .with_no_client_auth();
    Arc::new(config)
}

/// Tivi dùng chứng chỉ tự ký nên không xác thực được. Chỉ dùng cho kết nối tới tivi.
#[derive(Debug)]
struct SelfSigned(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for SelfSigned {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
