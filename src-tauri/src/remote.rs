use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pq_core::remote::{PairRateLimit, RemoteCommand, RemotePersist};
use pq_core::ws_coalesce::{CoalesceOpts, CoalesceSink, TermCoalescer};
use rand::{Rng as _, RngCore as _};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::{Message, Utf8Bytes};
use futures_util::{SinkExt as _, StreamExt as _};

use crate::cmd::Pq;
use crate::shared::{millis, GoogleOAuthConfig, RemoteInfo, TunnelState};
use crate::sync::RelaySyncEvent;

/// Internal tunnel lifecycle (mapped to TS `RemoteInfo['tunnel']` in [`RemoteManager::info`]).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TunnelStatus {
    Off,
    LocalOnly,
    Tunneled { name: String, addr: String, online_at: i64 },
    Restarting,
    Disabled,
}

pub const DEFAULT_PORT: u16 = 4747;
/// `/pair` is public: a 1 KiB JSON pin is all it ever carries.
const PAIR_MAX_BODY: usize = 1024;

#[derive(Clone)]
pub struct RelayHandle {
    inner: Arc<RelayInner>,
}

struct RelayInner {
    tx: tokio::sync::broadcast::Sender<String>,
    msgs: std::sync::Mutex<std::collections::VecDeque<RelaySyncEvent>>,
    count: std::sync::Mutex<u32>,
}

impl RelayHandle {
    pub fn new() -> Self {
        let (tx, _) = tokio::sync::broadcast::channel(256);
        RelayHandle {
            inner: Arc::new(RelayInner {
                tx,
                msgs: std::sync::Mutex::new(std::collections::VecDeque::new()),
                count: std::sync::Mutex::new(0),
            }),
        }
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<String> {
        self.inner.tx.subscribe()
    }

    /// queue + broadcast a local event to every connected remote device
    pub fn ev(&self, ev: RelaySyncEvent) {
        let json = serde_json::to_string(&ev).unwrap_or_default();
        {
            let mut q = self.inner.msgs.lock().unwrap();
            q.push_back(ev);
            while q.len() > 500 {
                q.pop_front();
            }
        }
        {
            let mut c = self.inner.count.lock().unwrap();
            *c = c.wrapping_add(1);
        }
        let _ = self.inner.tx.send(json);
    }

    pub fn queued(&self, limit: usize) -> Vec<String> {
        let q = self.inner.msgs.lock().unwrap();
        q.iter()
            .rev()
            .take(limit)
            .map(|e| serde_json::to_string(e).unwrap_or_default())
            .collect()
    }
}

struct SocketEntry {
    tx: tokio::sync::mpsc::UnboundedSender<Message>,
    coalescer: TermCoalescer,
}

struct SocketSink {
    tx: tokio::sync::mpsc::UnboundedSender<Message>,
    queued: Arc<AtomicUsize>,
}

impl CoalesceSink for SocketSink {
    fn send(&mut self, msg: serde_json::Value) {
        if let Ok(text) = serde_json::to_string(&msg) {
            let len = text.len();
            if self.tx.send(Message::Text(Utf8Bytes::from(text))).is_ok() {
                self.queued.fetch_add(len, Ordering::SeqCst);
            }
        }
    }
    fn buffered_amount(&self) -> usize {
        self.queued.load(Ordering::SeqCst)
    }
}

struct Inner {
    status: Mutex<TunnelStatus>,
    enabled: Mutex<bool>,
    token: Mutex<String>,
    pin: Mutex<String>,
    wan_url: Mutex<Option<String>>,
    tunnel_error: Mutex<String>,
    persist_enabled: Mutex<bool>,
    device_id: Mutex<String>,
    pair: Mutex<PairRateLimit>,
    sockets: Mutex<HashMap<u64, SocketEntry>>,
    next_socket: AtomicU64,
    tunnel_child: Mutex<Option<std::process::Child>>,
    listen_handle: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

#[derive(Clone)]
pub struct RemoteManager {
    pub app: AppHandle,
    pub port: u16,
    pub relay: RelayHandle,
    inner: Arc<Inner>,
}

fn persist_path() -> PathBuf {
    pq_core::env::user_data_dir().join("remote.json")
}

fn hex_of(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn random_token() -> String {
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex_of(&bytes)
}

fn random_pin() -> String {
    rand::thread_rng().gen_range(100_000..=999_999).to_string()
}

fn valid_pin(pin: &str) -> bool {
    pin.len() == 6 && pin.chars().all(|c| c.is_ascii_digit())
}

/// Constant-time comparison (SHA-256 hashes + XOR accumulate; length checked).
fn safe_eq(a: &str, b: &str) -> bool {
    use sha2::{Digest, Sha256};
    let ha = Sha256::digest(a.as_bytes());
    let hb = Sha256::digest(b.as_bytes());
    let mut diff = 0u8;
    for i in 0..ha.len() {
        diff |= ha[i] ^ hb[i];
    }
    diff == 0 && a.len() == b.len()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key {
            return Some(
                percent_encoding::percent_decode_str(v)
                    .decode_utf8_lossy()
                    .to_string(),
            );
        }
    }
    None
}

fn json_resp(code: u16, body: serde_json::Value) -> Vec<u8> {
    let reason = match code {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let text = body.to_string();
    format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    )
    .into_bytes()
}

fn text_resp(code: u16, mime: &str, body: &[u8]) -> Vec<u8> {
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let mut out = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

fn close_policy(tx: &tokio::sync::mpsc::UnboundedSender<Message>) {
    let _ = tx.send(Message::Close(Some(CloseFrame {
        code: CloseCode::Policy,
        reason: Utf8Bytes::from_static("invalid command"),
    })));
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

impl RemoteManager {
    pub fn new(app: AppHandle) -> Self {
        let inner = Arc::new(Inner {
            status: Mutex::new(TunnelStatus::Off),
            enabled: Mutex::new(false),
            token: Mutex::new(String::new()),
            pin: Mutex::new(String::new()),
            wan_url: Mutex::new(None),
            tunnel_error: Mutex::new(String::new()),
            persist_enabled: Mutex::new(false),
            device_id: Mutex::new(String::new()),
            pair: Mutex::new(PairRateLimit::default()),
            sockets: Mutex::new(HashMap::new()),
            next_socket: AtomicU64::new(1),
            tunnel_child: Mutex::new(None),
            listen_handle: Mutex::new(None),
        });
        let manager = RemoteManager {
            app,
            port: DEFAULT_PORT,
            relay: RelayHandle::new(),
            inner,
        };
        manager.load_persist();
        let need_save = manager.ensure_credentials();
        if need_save {
            manager.save_persist();
        }
        manager
    }

    /// Kept for compatibility with existing call sites: returns a handle sharing state.
    pub fn clone_for_conn(&self) -> RemoteManager {
        self.clone()
    }

    fn ensure_credentials(&self) -> bool {
        let mut changed = false;
        {
            let token = self.inner.token.lock().unwrap();
            if token.len() < 16 {
                drop(token);
                *self.inner.token.lock().unwrap() = random_token();
                changed = true;
            }
        }
        {
            let pin = self.inner.pin.lock().unwrap();
            if !valid_pin(&pin) {
                drop(pin);
                *self.inner.pin.lock().unwrap() = random_pin();
                changed = true;
            }
        }
        {
            let mut device = self.inner.device_id.lock().unwrap();
            if device.len() < 8 {
                let mut bytes = [0u8; 8];
                rand::thread_rng().fill_bytes(&mut bytes);
                *device = hex_of(&bytes);
                changed = true;
            }
        }
        changed
    }

    fn load_persist(&self) {
        let path = persist_path();
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return;
        };
        let cleaned = raw.trim_start_matches('\u{feff}');
        let Ok(p) = serde_json::from_str::<RemotePersist>(cleaned) else {
            return;
        };
        if p.token.len() >= 16 {
            *self.inner.token.lock().unwrap() = p.token;
        }
        if valid_pin(&p.pin) {
            *self.inner.pin.lock().unwrap() = p.pin;
        }
        if let Some(dev) = p.device_id.filter(|d| d.len() >= 8) {
            *self.inner.device_id.lock().unwrap() = dev;
        }
        *self.inner.persist_enabled.lock().unwrap() = p.enabled;
    }

    fn save_persist(&self) {
        let path = persist_path();
        if let Some(dir) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(dir) {
                eprintln!("pq: remote persist dir failed: {e}");
                return;
            }
        }
        let persist = RemotePersist {
            enabled: *self.inner.persist_enabled.lock().unwrap(),
            token: self.inner.token.lock().unwrap().clone(),
            pin: self.inner.pin.lock().unwrap().clone(),
            wan_url: self.inner.wan_url.lock().unwrap().clone(),
            device_id: Some(self.inner.device_id.lock().unwrap().clone()),
        };
        match serde_json::to_string_pretty(&persist) {
            Ok(text) => {
                if let Err(e) = std::fs::write(&path, text) {
                    eprintln!("pq: remote persist write failed: {e}");
                }
            }
            Err(e) => eprintln!("pq: remote persist serialize failed: {e}"),
        }
    }

    /// TS-shaped `RemoteInfo` (`{ enabled, pin, port, urls, wanUrl, tunnel, tunnelError, clients }`).
    pub fn info(&self) -> RemoteInfo {
        let enabled = *self.inner.enabled.lock().unwrap();
        let status = self.inner.status.lock().unwrap().clone();
        let tunnel = match &status {
            TunnelStatus::Off | TunnelStatus::Disabled | TunnelStatus::LocalOnly => TunnelState::Off,
            TunnelStatus::Tunneled { .. } => TunnelState::Up,
            TunnelStatus::Restarting => TunnelState::Starting,
        };
        let wan_url = self.inner.wan_url.lock().unwrap().clone();
        let mut urls: Vec<String> = Vec::new();
        if enabled {
            if let Some(u) = &wan_url {
                urls.push(u.clone());
            }
            if let Ok(ip) = local_ip_address::local_ip() {
                let s = format!("http://{ip}:{}", self.port);
                if !urls.contains(&s) {
                    urls.push(s);
                }
            }
            let local = format!("http://127.0.0.1:{}", self.port);
            if !urls.contains(&local) {
                urls.push(local);
            }
        }
        RemoteInfo {
            enabled,
            pin: self.inner.pin.lock().unwrap().clone(),
            port: self.port,
            urls,
            wan_url: if enabled { wan_url } else { None },
            tunnel: if enabled { tunnel } else { TunnelState::Off },
            tunnel_error: if enabled {
                self.inner.tunnel_error.lock().unwrap().clone()
            } else {
                String::new()
            },
            clients: self.inner.sockets.lock().unwrap().len() as u32,
        }
    }

    fn emit_changed(&self) {
        if let Err(e) = self.app.emit("remote:changed", self.info()) {
            eprintln!("pq: emit remote:changed failed: {e}");
        }
    }

    fn set_status(&self, s: TunnelStatus) {
        *self.inner.status.lock().unwrap() = s;
        self.emit_changed();
    }

    fn public_snapshot(&self) -> serde_json::Value {
        match self.app.try_state::<Pq>() {
            Some(st) => {
                let mut snap = st.state.lock().unwrap().clone();
                // NEVER leak the OAuth client secret to a remote device.
                snap.google = GoogleOAuthConfig {
                    client_id: String::new(),
                    client_secret: String::new(),
                };
                serde_json::to_value(&snap).unwrap_or_else(|_| serde_json::json!({}))
            }
            None => serde_json::json!({}),
        }
    }

    pub async fn start(&self) -> Result<RemoteInfo, String> {
        if *self.inner.enabled.lock().unwrap() {
            if self.inner.listen_handle.lock().unwrap().is_some() {
                return Ok(self.info());
            }
        }
        self.load_persist();
        if self.ensure_credentials() {
            self.save_persist();
        }
        let listener = TcpListener::bind(format!("0.0.0.0:{}", self.port))
            .await
            .map_err(|e| format!("nie udało się otworzyć portu {}: {e}", self.port))?;
        *self.inner.enabled.lock().unwrap() = true;
        *self.inner.persist_enabled.lock().unwrap() = true;
        *self.inner.status.lock().unwrap() = TunnelStatus::LocalOnly;
        self.save_persist();
        let mgr = self.clone();
        let mut relay_rx = self.relay.subscribe();
        let handle = tauri::async_runtime::spawn(async move {
            loop {
                tokio::select! {
                    acc = listener.accept() => {
                        match acc {
                            Ok((stream, _)) => {
                                let m = mgr.clone();
                                tauri::async_runtime::spawn(async move { m.on_conn(stream).await; });
                            }
                            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                        }
                    }
                    msg = relay_rx.recv() => {
                        if let Ok(json) = msg {
                            mgr.broadcast_raw(&json);
                        }
                    }
                }
            }
        });
        *self.inner.listen_handle.lock().unwrap() = Some(handle);
        self.emit_changed();
        Ok(self.info())
    }

    /// Close the server, stop cloudflared and drop every connected client.
    pub fn stop(&self, forget: bool) -> RemoteInfo {
        if let Some(h) = self.inner.listen_handle.lock().unwrap().take() {
            h.abort();
        }
        *self.inner.enabled.lock().unwrap() = false;
        self.kill_tunnel_child();
        {
            let mut socks = self.inner.sockets.lock().unwrap();
            for (_, entry) in socks.drain() {
                entry.coalescer.dispose();
                drop(entry.tx);
            }
        }
        if forget {
            *self.inner.persist_enabled.lock().unwrap() = false;
        }
        *self.inner.status.lock().unwrap() = TunnelStatus::Off;
        *self.inner.wan_url.lock().unwrap() = None;
        *self.inner.tunnel_error.lock().unwrap() = String::new();
        self.save_persist();
        self.emit_changed();
        self.info()
    }

    /// New 6-digit PIN, pair failures reset (token and connected clients unchanged, per TS).
    pub fn regen_pin(&self) -> RemoteInfo {
        *self.inner.pin.lock().unwrap() = random_pin();
        *self.inner.pair.lock().unwrap() = PairRateLimit::default();
        self.save_persist();
        self.emit_changed();
        self.info()
    }

    pub fn token(&self) -> String {
        self.inner.token.lock().unwrap().clone()
    }

    fn note_pair_fail(&self) {
        let now = millis();
        let mut p = self.inner.pair.lock().unwrap();
        p.fails = p.fails.saturating_add(1);
        if p.fails >= 5 {
            p.blocked_until_ms = now + 45_000;
            p.fails = 0;
        }
    }

    fn pair_allowed(&self) -> bool {
        self.inner.pair.lock().unwrap().is_blocked(millis())
    }

    /// Terminal output fan-out (per-socket coalesced 16 ms batches).
    pub fn push_term(&self, pane_id: &str, data: &str) {
        let socks = self.inner.sockets.lock().unwrap();
        for entry in socks.values() {
            entry.coalescer.push(pane_id, data);
        }
    }

    pub fn push_exit(&self, pane_id: &str, code: i32) {
        self.broadcast(&serde_json::json!({ "e": "exit", "paneId": pane_id, "code": code }));
    }

    /// control frames (state/exit/…) — flush each peer's terminal tail first
    fn broadcast(&self, msg: &serde_json::Value) {
        let Ok(text) = serde_json::to_string(msg) else {
            return;
        };
        self.broadcast_raw(&text);
    }

    fn broadcast_raw(&self, text: &str) {
        let socks = self.inner.sockets.lock().unwrap();
        for entry in socks.values() {
            entry.coalescer.flush();
            let _ = entry.tx.send(Message::Text(Utf8Bytes::from(text.to_string())));
        }
    }

    fn kill_tunnel_child(&self) {
        let mut c = self.inner.tunnel_child.lock().unwrap();
        if let Some(child) = c.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        *c = None;
    }

    // ------------------------------------------------------------ HTTP / WS

    async fn on_conn(&self, mut stream: TcpStream) {
        let mut peek_buf = [0u8; 4096];
        let n = match tokio::time::timeout(Duration::from_millis(1500), stream.peek(&mut peek_buf)).await {
            Ok(Ok(n)) if n > 0 => n,
            _ => return,
        };
        let head = String::from_utf8_lossy(&peek_buf[..n]).to_string();
        let mut is_ws = false;
        for line in head.lines().skip(1) {
            let l = line.to_ascii_lowercase();
            if l.is_empty() {
                break;
            }
            if l.starts_with("upgrade:") && l.contains("websocket") {
                is_ws = true;
            }
        }
        let req_line = head.lines().next().unwrap_or("").to_string();
        let raw_path = req_line.split_whitespace().nth(1).unwrap_or("/").to_string();
        let (path, query) = match raw_path.split_once('?') {
            Some((p, q)) => (p.to_string(), q.to_string()),
            None => (raw_path, String::new()),
        };
        if is_ws {
            let token = query_param(&query, "token").unwrap_or_default();
            let enabled = *self.inner.enabled.lock().unwrap();
            let expected = self.inner.token.lock().unwrap().clone();
            if !enabled || path != "/ws" || !safe_eq(&token, &expected) {
                let _ = stream
                    .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
                return;
            }
            match tokio_tungstenite::accept_async(stream).await {
                Ok(ws) => self.serve_ws(ws).await,
                Err(e) => eprintln!("pq: remote ws upgrade failed: {e}"),
            }
            return;
        }
        let Some((method, http_path, body)) = read_http_request(&mut stream).await else {
            let _ = stream
                .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
            return;
        };
        let resp = self.handle_http(&method, &http_path, &body);
        let _ = stream.write_all(&resp).await;
    }

    fn handle_http(&self, method: &str, raw_path: &str, body: &[u8]) -> Vec<u8> {
        let path = raw_path.split('?').next().unwrap_or("/");
        if method == "POST" && path == "/pair" {
            if body.len() > PAIR_MAX_BODY {
                self.note_pair_fail();
                return json_resp(413, serde_json::json!({ "error": "za duże żądanie" }));
            }
            let pin = serde_json::from_slice::<serde_json::Value>(body)
                .ok()
                .and_then(|v| v.get("pin").and_then(|p| p.as_str()).map(|s| s.to_string()))
                .unwrap_or_default();
            if !self.pair_allowed() {
                return json_resp(429, serde_json::json!({ "error": "za dużo prób, chwila i jeszcze raz" }));
            }
            let enabled = *self.inner.enabled.lock().unwrap();
            let expected = self.inner.pin.lock().unwrap().clone();
            if !enabled || expected.is_empty() || !safe_eq(&pin, &expected) {
                self.note_pair_fail();
                return json_resp(401, serde_json::json!({ "error": "zły PIN" }));
            }
            *self.inner.pair.lock().unwrap() = PairRateLimit::default();
            let token = self.inner.token.lock().unwrap().clone();
            let wan_url = self.inner.wan_url.lock().unwrap().clone();
            return json_resp(
                200,
                serde_json::json!({ "token": token, "port": self.port, "url": wan_url }),
            );
        }
        if path == "/ping" || path == "/health" {
            return text_resp(200, "text/plain", b"pq");
        }
        // bundled phone UI: Tauri copies `../out/phone` to `<resource>/_up_/out/phone`;
        // older bundles used `<resource>/ui`; dev checkouts keep it in `out/phone`.
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Ok(res) = self.app.path().resource_dir() {
            roots.push(res.join("ui"));
            roots.push(res.join("_up_").join("out").join("phone"));
            roots.push(res.join("out").join("phone"));
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                roots.push(dir.join("out").join("phone"));
                if let Some(root) = dir.ancestors().nth(3) {
                    roots.push(root.join("out").join("phone"));
                }
            }
        }
        let root = roots
            .iter()
            .find(|p| p.join("index.html").exists())
            .cloned()
            .unwrap_or_default();
        let decoded = percent_encoding::percent_decode_str(path)
            .decode_utf8_lossy()
            .to_string();
        let rel = decoded.trim_start_matches('/');
        let rel = if rel.is_empty() || rel == "ui" {
            "index.html"
        } else if let Some(stripped) = rel.strip_prefix("ui/") {
            stripped
        } else {
            rel
        };
        if rel.contains("..") || rel.contains(':') || rel.contains('\\') {
            return text_resp(403, "text/plain; charset=utf-8", b"forbidden");
        }
        let file = root.join(rel);
        match std::fs::read(&file) {
            Ok(body) => text_resp(200, mime_of(&file), &body),
            Err(_) => text_resp(404, "text/plain; charset=utf-8", b"NO"),
        }
    }

    async fn serve_ws(&self, ws: tokio_tungstenite::WebSocketStream<TcpStream>) {
        let (mut write, mut read) = ws.split();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
        let queued = Arc::new(AtomicUsize::new(0));
        let sink = Box::new(SocketSink {
            tx: tx.clone(),
            queued: queued.clone(),
        });
        let coalescer = TermCoalescer::new(sink, CoalesceOpts::default());
        let id = self.inner.next_socket.fetch_add(1, Ordering::SeqCst);
        self.inner.sockets.lock().unwrap().insert(
            id,
            SocketEntry {
                tx: tx.clone(),
                coalescer,
            },
        );
        self.emit_changed();

        let hello = serde_json::json!({
            "e": "hello",
            "snapshot": self.public_snapshot(),
            "token": self.inner.token.lock().unwrap().clone(),
        });
        let _ = tx.send(Message::Text(Utf8Bytes::from(hello.to_string())));

        let mut beat = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_secs(20),
            Duration::from_secs(20),
        );
        loop {
            tokio::select! {
                maybe = read.next() => {
                    match maybe {
                        Some(Ok(Message::Text(t))) => {
                            let text = t.to_string();
                            self.handle_ws_text(&tx, &text).await;
                        }
                        Some(Ok(Message::Close(_))) | None => break,
                        Some(Err(_)) => break,
                        _ => {}
                    }
                }
                out = rx.recv() => {
                    match out {
                        Some(msg) => {
                            let len = match &msg {
                                Message::Text(t) => t.as_str().len(),
                                _ => 0,
                            };
                            if write.send(msg).await.is_err() {
                                break;
                            }
                            let _ = queued.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
                                Some(v.saturating_sub(len))
                            });
                        }
                        None => break,
                    }
                }
                _ = beat.tick() => {
                    let _ = tx.send(Message::Text(Utf8Bytes::from("{\"e\":\"ping\"}")));
                }
            }
        }
        self.inner.sockets.lock().unwrap().remove(&id);
        self.emit_changed();
    }

    async fn handle_ws_text(
        &self,
        tx: &tokio::sync::mpsc::UnboundedSender<Message>,
        raw: &str,
    ) {
        let parsed: serde_json::Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(_) => {
                close_policy(tx);
                return;
            }
        };
        let Some(obj) = parsed.as_object() else {
            close_policy(tx);
            return;
        };
        let m = obj.get("m").and_then(|v| v.as_str()).unwrap_or("");
        if m.is_empty() {
            close_policy(tx);
            return;
        }
        if let Some(id) = obj.get("id") {
            if !id.is_string() || id.as_str().unwrap_or("").is_empty() {
                close_policy(tx);
                return;
            }
        }
        if let Some(a) = obj.get("a") {
            if !a.is_array() {
                close_policy(tx);
                return;
            }
        }
        if m == "ping" {
            return;
        }
        if !*self.inner.enabled.lock().unwrap() {
            return;
        }
        let cmd = RemoteCommand {
            id: obj.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()),
            m: m.to_string(),
            a: obj.get("a").and_then(|v| v.as_array()).cloned(),
        };
        let result = dispatch_remote(&self.app, &cmd).await;
        if let Some(id) = cmd.id {
            let reply = match result {
                Ok(r) => serde_json::json!({ "id": id, "ok": true, "r": r }),
                Err(e) => serde_json::json!({ "id": id, "ok": false, "error": e }),
            };
            let _ = tx.send(Message::Text(Utf8Bytes::from(reply.to_string())));
        }
    }
}

async fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut data: Vec<u8> = Vec::new();
    let mut buf = [0u8; 2048];
    let mut header_end: Option<usize> = None;
    while header_end.is_none() {
        if data.len() > 32 * 1024 {
            return None;
        }
        let n = tokio::time::timeout_at(deadline, stream.read(&mut buf))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(pos) = find_subslice(&data, b"\r\n\r\n") {
            header_end = Some(pos + 4);
        }
    }
    let end = header_end?;
    let head = String::from_utf8_lossy(&data[..end]).to_string();
    let mut lines = head.lines();
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next().unwrap_or("/").to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().unwrap_or(0);
            }
        }
    }
    if content_length > 2 * 1024 * 1024 {
        return None;
    }
    let mut body = data[end..].to_vec();
    while body.len() < content_length {
        let remain = content_length - body.len();
        let read_len = remain.min(buf.len());
        let n = tokio::time::timeout_at(deadline, stream.read(&mut buf[..read_len]))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    if content_length > 0 && body.len() > content_length {
        body.truncate(content_length);
    }
    Some((method, path, body))
}

// ------------------------------------------------------------ remote command dispatch

async fn dispatch_remote(app: &AppHandle, cmd: &RemoteCommand) -> Result<serde_json::Value, String> {
    let a = cmd.a.clone().unwrap_or_default();
    let st = app
        .try_state::<Pq>()
        .ok_or_else(|| "state not ready".to_string())?;
    match cmd.m.as_str() {
        "state" => {
            let mut snap = st.state.lock().unwrap().clone();
            snap.google = GoogleOAuthConfig {
                client_id: String::new(),
                client_secret: String::new(),
            };
            serde_json::to_value(&snap).map_err(|e| e.to_string())
        }
        "workspaces.select" => {
            let id = a
                .first()
                .and_then(|v| if v.is_null() { None } else { v.as_str().map(|s| s.to_string()) });
            let snap = {
                let mut g = st.state.lock().unwrap();
                g.active_workspace_id = id.clone();
                g.clone()
            };
            crate::cmd::emit_state(app, &snap)?;
            Ok(serde_json::json!(id))
        }
        "workspaces.remove" => {
            let id = a
                .first()
                .and_then(|v| v.as_str())
                .ok_or_else(|| "invalid workspace id".to_string())?
                .to_string();
            crate::cmd::workspace_remove(app.clone(), app.state::<Pq>(), id)?;
            Ok(serde_json::json!(true))
        }
        "workspaces.create" => {
            let input = a.first().and_then(|v| v.as_object()).cloned().unwrap_or_default();
            let title = input.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let cwd = input.get("cwd").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let layout = input
                .get("layout")
                .and_then(|v| v.as_u64())
                .ok_or_else(|| "Invalid layout".to_string())? as u8;
            let engines: Vec<crate::engines::EngineId> = input
                .get("engines")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| e.as_str())
                        .filter_map(crate::engines::EngineId::parse)
                        .collect()
                })
                .unwrap_or_default();
            let ws = crate::cmd::workspace_create(
                app.clone(),
                app.state::<Pq>(),
                title,
                cwd,
                layout,
                engines,
            )?;
            serde_json::to_value(&ws).map_err(|e| e.to_string())
        }
        "workspaces.setPane" => {
            let workspace_id = a
                .first()
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Invalid pane patch".to_string())?
                .to_string();
            let pane_id = a
                .get(1)
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Invalid pane patch".to_string())?
                .to_string();
            let patch_value = a
                .get(2)
                .cloned()
                .ok_or_else(|| "Invalid pane patch".to_string())?;
            if !patch_value.is_object() {
                return Err("Invalid pane patch".to_string());
            }
            let patch: crate::shared::PanePatch = serde_json::from_value(patch_value)
                .map_err(|_| "Invalid pane patch".to_string())?;
            crate::cmd::workspace_set_pane(
                app.clone(),
                app.state::<Pq>(),
                workspace_id,
                pane_id,
                patch,
            )?;
            Ok(serde_json::json!(true))
        }
        "term.write" => {
            let pane_id = a.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
            let data = a.get(1).and_then(|v| v.as_str()).unwrap_or("").to_string();
            st.pty.write(&pane_id, &data);
            Ok(serde_json::json!(true))
        }
        "term.clear" => {
            let workspace_id = a.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
            let pane_id = a.get(1).and_then(|v| v.as_str()).unwrap_or("").to_string();
            st.sync.forget_session(&pane_id);
            st.pty.kill_pane(&pane_id);
            let snap = {
                let mut g = st.state.lock().unwrap();
                if let Some(ws) = g.workspaces.iter_mut().find(|w| w.id == workspace_id) {
                    if let Some(p) = ws.panes.iter_mut().find(|p| p.id == pane_id) {
                        p.engine = None;
                        p.title = "idle".to_string();
                        p.title_locked = Some(false);
                        p.model = None;
                    }
                    pq_core::store::touch_workspace(ws);
                }
                g.clone()
            };
            crate::cmd::emit_state(app, &snap)?;
            Ok(serde_json::json!(true))
        }
        "panes.fill" => {
            let input = a
                .first()
                .and_then(|v| v.as_object())
                .ok_or_else(|| "Invalid fill request".to_string())?;
            let engine = input
                .get("engine")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Invalid fill request".to_string())?
                .to_string();
            let workspace_id = input
                .get("workspaceId")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let prompt = input
                .get("prompt")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let skip_pane_id = input
                .get("skipPaneId")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let ws_exists = {
                let g = st.state.lock().unwrap();
                match &workspace_id {
                    Some(id) => g.workspaces.iter().any(|w| w.id == *id),
                    None => g
                        .workspaces
                        .iter()
                        .any(|w| g.active_workspace_id.as_deref() == Some(w.id.as_str())),
                }
            };
            if !ws_exists {
                return Err("Unknown workspace for fill".to_string());
            }
            let slots = crate::cmd::panes_fill_impl(
                app.clone(),
                &st,
                engine,
                prompt,
                skip_pane_id,
                workspace_id,
            )
            .await?;
            Ok(serde_json::json!(slots))
        }
        other => Err(format!("unknown {other}")),
    }
}

pub fn mime_of(file: &std::path::Path) -> &'static str {
    match file.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "application/javascript; charset=utf-8",
        Some("mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        _ => "application/octet-stream",
    }
}

// ---- tunnel helpers -------------------------------------------------------

pub fn bin_dir() -> PathBuf {
    crate::env::app_bin_dir()
}

pub fn cloudflared_path() -> PathBuf {
    let d = bin_dir();
    let direct = d.join("cloudflared.exe");
    if direct.exists() {
        return direct;
    }
    // PATH fallback
    if let Ok(path) = std::env::var("PATH") {
        for p in path.split(';') {
            let cand = std::path::Path::new(p).join("cloudflared.exe");
            if cand.exists() {
                return cand;
            }
        }
    }
    direct
}

pub async fn ensure_cloudflared() -> Result<PathBuf, String> {
    let p = cloudflared_path();
    if p.exists() {
        return Ok(p);
    }
    let url = "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe";
    let _ = std::fs::create_dir_all(&crate::env::app_bin_dir());
    let tmp = crate::env::app_bin_dir().join("cloudflared.exe.download");
    let bytes = reqwest::Client::new()
        .get(url)
        .send()
        .await
        .map_err(|e| format!("download failed: {e}"))?
        .bytes()
        .await
        .map_err(|e| format!("download failed: {e}"))?;
    std::fs::write(&tmp, &bytes).map_err(|e| format!("write failed: {e}"))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("rename failed: {e}"))?;
    Ok(p)
}

pub async fn spawn_tunnel(mgr: &RemoteManager, name: &str) -> Result<String, String> {
    mgr.kill_tunnel_child();
    mgr.set_status(TunnelStatus::Restarting);

    let exe = cloudflared_path();
    let mut child = std::process::Command::new(&exe)
        .args([
            "tunnel",
            "--no-autoupdate",
            "--url",
            &format!("http://127.0.0.1:{}", mgr.port),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("cloudflared failed to start: {e}"))?;

    let public = tunnel_hostname(&mut child, Duration::from_secs(15)).await;
    *mgr.inner.tunnel_child.lock().unwrap() = Some(child);

    let status = match &public {
        Some(host) => {
            *mgr.inner.wan_url.lock().unwrap() = Some(host.clone());
            *mgr.inner.tunnel_error.lock().unwrap() = String::new();
            TunnelStatus::Tunneled {
                name: name.to_string(),
                addr: host.clone(),
                online_at: millis(),
            }
        }
        None => {
            *mgr.inner.tunnel_error.lock().unwrap() =
                "cloudflared start failed (no tunnel URL within 15s)".to_string();
            TunnelStatus::Restarting
        }
    };
    mgr.set_status(status);
    mgr.save_persist();
    public.ok_or_else(|| "cloudflared start failed (no tunnel URL within 15s)".to_string())
}

/// poll cloudflared stdout/stderr for the assigned public hostname
async fn tunnel_hostname(child: &mut std::process::Child, timeout: Duration) -> Option<String> {
    use std::io::Read as _;

    let acc = Arc::new(Mutex::new(String::new()));

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let mut threads = Vec::new();
    if let Some(pipe) = stdout {
        let acc = Arc::clone(&acc);
        threads.push(std::thread::spawn(move || {
            let mut f = pipe;
            let mut chunk = [0u8; 1024];
            loop {
                match f.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        acc.lock().unwrap().push_str(&String::from_utf8_lossy(&chunk[..n]));
                        if acc.lock().unwrap().contains("trycloudflare.com") {
                            break;
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(40)),
                }
            }
        }));
    }
    if let Some(pipe) = stderr {
        let acc = Arc::clone(&acc);
        threads.push(std::thread::spawn(move || {
            let mut f = pipe;
            let mut chunk = [0u8; 1024];
            loop {
                match f.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        acc.lock().unwrap().push_str(&String::from_utf8_lossy(&chunk[..n]));
                        if acc.lock().unwrap().contains("trycloudflare.com") {
                            break;
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(40)),
                }
            }
        }));
    }

    let deadline = std::time::Instant::now() + timeout;
    loop {
        if std::time::Instant::now() > deadline {
            return None;
        }
        {
            let text = acc.lock().unwrap().clone();
            if let Some(idx) = text.find("trycloudflare.com") {
                let start = text[..idx]
                    .rfind(|c: char| !(c.is_alphanumeric() || c == '-' || c == '.'))
                    .map(|i| i + 1)
                    .unwrap_or(0);
                let sub = &text[start..idx + "trycloudflare.com".len()];
                if sub.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '.') {
                    return Some(format!("https://{sub}"));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

pub fn stop_tunnel(mgr: &RemoteManager) {
    mgr.kill_tunnel_child();
    *mgr.inner.wan_url.lock().unwrap() = None;
    *mgr.inner.tunnel_error.lock().unwrap() = String::new();
    mgr.set_status(TunnelStatus::Off);
    mgr.save_persist();
}

// module-level registry used by sync to locate any RemoteManager
pub mod reg {
    use std::sync::Mutex;
    use crate::sync::RelaySyncEvent;

    static RELAY: Mutex<Option<crate::remote::RelayHandle>> = Mutex::new(None);

    pub fn set(handle: crate::remote::RelayHandle) {
        *RELAY.lock().unwrap() = Some(handle);
    }

    pub fn get() -> Option<crate::remote::RelayHandle> {
        RELAY.lock().unwrap().clone()
    }

    pub fn ev(ev: RelaySyncEvent) {
        if let Some(h) = RELAY.lock().unwrap().clone() {
            h.ev(ev);
        }
    }
}
