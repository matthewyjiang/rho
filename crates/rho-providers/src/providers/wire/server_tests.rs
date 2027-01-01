use super::replies::Reply;
use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::PrivatePkcs8KeyDer;
use std::{future::Future, net::SocketAddr, sync::Arc};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::{handshake::server::Request, Message};

// This proxy terminates CONNECT itself. It never resolves or forwards a destination.
const HOSTS: &[&str] = &[
    "ollama.com",
    "api.openai.com",
    "api.anthropic.com",
    "bedrock-runtime.us-west-2.amazonaws.com",
    "generativelanguage.googleapis.com",
    "api.githubcopilot.com",
    "api.github.com",
    "api.moonshot.ai",
    "inference.poolside.ai",
    "openrouter.ai",
    "api.kimi.com",
    "token-plan.ap-southeast-1.maas.aliyuncs.com",
    "api.meta.ai",
    "opencode.ai",
    "api.minimax.io",
    "api.mistral.ai",
    "api.typesafe.ai",
    "api.x.ai",
];

pub(super) struct Server {
    listener: TcpListener,
    tls: TlsAcceptor,
    pub addr: SocketAddr,
}
impl Server {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cert = rcgen::generate_simple_self_signed(
            HOSTS.iter().map(|h| h.to_string()).collect::<Vec<_>>(),
        )
        .unwrap();
        let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
        let der = cert.cert.der();
        let config = rustls::ServerConfig::builder_with_provider(
            rustls::crypto::CryptoProvider::get_default()
                .unwrap()
                .clone(),
        )
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![der.clone()], key.into())
        .unwrap();
        crate::tls::TEST_PROXY
            .set((
                reqwest::Proxy::all(format!("http://{addr}")).unwrap(),
                reqwest::Certificate::from_der(der).unwrap(),
            ))
            .unwrap();
        Self {
            listener,
            addr,
            tls: Arc::new(config).into(),
        }
    }

    pub async fn record<T>(
        &self,
        reply: &Reply,
        call: impl Future<Output = T>,
    ) -> (Vec<String>, T) {
        let mut requests = Vec::new();
        tokio::pin!(call);
        loop {
            tokio::select! {
                result = &mut call => return (requests, result),
                request = self.serve(reply) => requests.push(request),
            }
        }
    }

    async fn serve(&self, reply: &Reply) -> String {
        let (socket, _) = self.listener.accept().await.unwrap();
        let mut initial = [0; 1];
        socket.peek(&mut initial).await.unwrap();
        if initial[0] == b'G' {
            return self.websocket(socket, reply).await;
        }
        let mut socket = BufReader::new(socket);
        if initial[0] == b'C' {
            let head = read_head(&mut socket).await;
            let host = head
                .split_whitespace()
                .nth(1)
                .unwrap()
                .strip_suffix(":443")
                .unwrap();
            assert!(HOSTS.contains(&host), "unexpected CONNECT: {host}");
            socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            let tls = self.tls.accept(socket).await.unwrap();
            self.http(BufReader::new(tls), Some(host), reply).await
        } else {
            self.http(socket, None, reply).await
        }
    }

    async fn http<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        mut socket: BufReader<S>,
        host: Option<&str>,
        reply: &Reply,
    ) -> String {
        let head = read_head(&mut socket).await;
        let mut lines = head.lines();
        let mut parts = lines.next().unwrap().split_whitespace();
        let method = parts.next().unwrap();
        let target = parts.next().unwrap();
        let url = if let Some(host) = host {
            format!("https://{host}{target}")
        } else {
            assert!(
                target.starts_with("http://127.0.0.1:11434/")
                    || target.starts_with(&format!("http://{}/", self.addr)),
                "unexpected HTTP: {target}"
            );
            target.into()
        };
        let headers = lines
            .take_while(|line| !line.is_empty())
            .map(|line| {
                let (name, value) = line.split_once(':').expect("HTTP header");
                (name, value.trim_start())
            })
            .collect::<Vec<_>>();
        assert!(
            !headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("transfer-encoding")),
            "expected a buffered request, got {head}"
        );
        let length = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .map(|(_, v)| v.parse().unwrap())
            .unwrap_or_else(|| {
                assert_eq!(method, "GET");
                0
            });
        let mut body = vec![0; length];
        socket.read_exact(&mut body).await.unwrap();
        let request = self.request(method, &url, headers, String::from_utf8(body).unwrap());
        let response = reply.http(&url);
        socket.write_all(response.as_bytes()).await.unwrap();
        socket.flush().await.unwrap();
        request
    }

    async fn websocket(&self, socket: TcpStream, reply: &Reply) -> String {
        let mut head = None;
        let mut ws = tokio_tungstenite::accept_hdr_async(socket, |req: &Request, response| {
            head = Some((req.uri().to_string(), req.headers().clone()));
            Ok(response)
        })
        .await
        .unwrap();
        let (path, headers) = head.unwrap();
        let frame = ws.next().await.unwrap().unwrap().into_text().unwrap();
        let request = self.request(
            "GET",
            &format!("ws://{}{path}", self.addr),
            headers
                .iter()
                .map(|(k, v)| (k.as_str(), v.to_str().unwrap()))
                .collect(),
            frame.to_string(),
        );
        for event in &reply.events {
            ws.send(Message::Text(event.clone().into())).await.unwrap();
        }
        if reply.events.is_empty() || reply.broken {
            ws.close(None).await.unwrap();
        }
        request
    }

    fn request(
        &self,
        method: &str,
        url: &str,
        mut headers: Vec<(&str, &str)>,
        body: String,
    ) -> String {
        // Codex alone needs an endpoint override for its direct WebSocket. Restore
        // the production authority checked at construction for both transports.
        let mut url = url
            .replace(&format!("ws://{}/", self.addr), "wss://chatgpt.com/")
            .replace(&format!("http://{}/", self.addr), "https://chatgpt.com/");
        // Keep duplicate values in wire order and the exact serialized body. Only
        // the header-name order varies with the HTTP implementation.
        let mut rows = Vec::new();
        headers.sort_by_key(|(name, _)| *name);
        for (name, value) in headers {
            let mut value = value.to_owned();
            match name {
                "host" if value == self.addr.to_string() => value = "chatgpt.com".into(),
                "sec-websocket-key" => {
                    assert_eq!(value.len(), 24);
                    value = "<nonce>".into();
                }
                "x-opencode-session" if value.starts_with("rho:") && value.len() == 36 => {
                    assert!(value[4..].chars().all(|c| c.is_ascii_hexdigit()));
                    value = "rho:<random>".into();
                }
                "x-amz-date" => {
                    chrono::NaiveDateTime::parse_from_str(&value, "%Y%m%dT%H%M%SZ").unwrap();
                    value = "<date>".into();
                }
                "authorization" if value.starts_with("AWS4-HMAC-SHA256 ") => {
                    let (fields, sig) = value.split_once("Signature=").unwrap();
                    assert_eq!(hex::decode(sig).unwrap().len(), 32);
                    let date = fields.split('/').nth(1).unwrap();
                    chrono::NaiveDate::parse_from_str(date, "%Y%m%d").unwrap();
                    value = format!("{}Signature=<signature>", fields.replace(date, "<day>"));
                }
                "authorization" if url.contains("ollama.com/") && url.contains("ts=") => {
                    let (path, ts) = url.rsplit_once("ts=").unwrap();
                    ts.parse::<u64>().unwrap();
                    let dir = std::env::var_os("OLLAMA_DEVICE_KEY_DIR").unwrap();
                    let key =
                        crate::auth::ollama_device::OllamaDeviceKey::load_from_dir(dir.as_ref())
                            .unwrap();
                    let challenge = format!("{method},{}", &url["https://ollama.com".len()..]);
                    assert_eq!(value, key.sign_authorization(&challenge).unwrap());
                    url = format!("{path}ts=<time>");
                    value = "<device>:<signature>".into();
                }
                _ => {}
            }
            rows.push(format!("{name}: {value}"));
        }
        format!("{method} {url}\n{}\n{body}", rows.join("\n"))
    }
}

async fn read_head<S: AsyncRead + Unpin>(socket: &mut BufReader<S>) -> String {
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        assert_ne!(socket.read_line(&mut head).await.unwrap(), 0);
    }
    head
}
