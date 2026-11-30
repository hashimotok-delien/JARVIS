//! Loopback HTTP control API so Stream Deck and other tools can drive JARVIS.
//!
//! The server only ever binds `127.0.0.1`, so it is reachable from the local
//! machine and from a local Stream Deck plugin, never from the network.

use tauri::{AppHandle, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::models::{Settings, StreamDeckSettings};
use crate::state::AppState;

const CONTROL_PAGE: &str = r#"<!doctype html>
<html lang="ja">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>J.A.R.V.I.S. Control</title>
<style>
  :root { color-scheme: dark; }
  body { margin: 0; font-family: system-ui, sans-serif; background: #0a111a;
         color: #dbe7f3; display: flex; justify-content: center; padding: 24px; }
  main { width: min(560px, 100%); }
  h1 { font-size: 16px; letter-spacing: .25em; color: #00e5ff; margin: 0 0 4px; }
  p.sub { margin: 0 0 16px; font-size: 11px; color: #6b8299; }
  .grid { display: grid; grid-template-columns: 1fr 1fr; gap: 8px; }
  button { padding: 12px; border-radius: 8px; border: 1px solid #1d3a52;
           background: #101c29; color: #cfe6f5; font-size: 13px; cursor: pointer; }
  button:hover { border-color: #00e5ff; color: #00e5ff; }
  #status { margin-top: 16px; font-size: 12px; line-height: 1.7; color: #8fb3cc;
            border: 1px solid #14293a; border-radius: 8px; padding: 10px 12px; }
  code { color: #00e5ff; }
</style>
</head>
<body>
<main>
  <h1>J.A.R.V.I.S. CONTROL</h1>
  <p class="sub">ローカル制御 API ・ <code>http://127.0.0.1:__PORT__</code></p>
  <div class="grid">
    <button onclick="act('toggle_mute')">ミュート切替</button>
    <button onclick="act('toggle_hands_free')">ハンズフリー切替</button>
    <button onclick="act('voice_toggle')">音声入力</button>
    <button onclick="act('toggle_hud')">HUD 表示切替</button>
    <button onclick="act('show_main')">メイン表示</button>
    <button onclick="act('toggle_main')">メイン表示切替</button>
  </div>
  <div id="status">読み込み中…</div>
</main>
<script>
  const token = "__TOKEN__";
  const q = token ? "?token=" + encodeURIComponent(token) : "";
  async function act(name) {
    try { await fetch("/action/" + name + q, { method: "POST" }); } catch (e) {}
    refresh();
  }
  async function refresh() {
    try {
      const res = await fetch("/status" + q);
      const s = await res.json();
      document.getElementById("status").textContent =
        "ミュート: " + (s.muted ? "ON" : "OFF") +
        " / ハンズフリー: " + (s.handsFree ? "ON" : "OFF") +
        " / 音声: " + s.voiceState +
        " / HUD: " + (s.hudVisible ? "表示" : "非表示") +
        " / メイン: " + (s.mainVisible ? "表示" : "非表示");
    } catch (e) {
      document.getElementById("status").textContent = "接続できません";
    }
  }
  refresh();
  setInterval(refresh, 2000);
</script>
</body>
</html>"#;

/// A running control server. Dropping/`shutdown()` aborts the accept loop.
pub struct ControlServer {
    pub port: u16,
    token: std::sync::Arc<std::sync::RwLock<String>>,
    task: tauri::async_runtime::JoinHandle<()>,
}

impl ControlServer {
    fn shutdown(self) {
        self.task.abort();
    }
}

/// What the HTTP layer needs from JARVIS. Implemented by `AppBackend`, and by
/// a fake in tests so the real socket handling can be exercised.
trait ControlBackend: Send + Sync {
    fn port(&self) -> u16;
    fn status(&self) -> serde_json::Value;
    fn action(&self, name: &str) -> Result<String, String>;
}

struct AppBackend {
    app: AppHandle,
    port: u16,
}

impl ControlBackend for AppBackend {
    fn port(&self) -> u16 {
        self.port
    }

    fn status(&self) -> serde_json::Value {
        status_json(&self.app)
    }

    fn action(&self, name: &str) -> Result<String, String> {
        run_action(&self.app, name)
    }
}

/// Start, stop or restart the control server to match the saved settings.
pub fn apply(app: &AppHandle, settings: &Settings) {
    let state = app.state::<AppState>();
    let Ok(mut slot) = state.control.lock() else {
        return;
    };

    let desired = if settings.stream_deck.enabled {
        Some(settings.stream_deck.clone())
    } else {
        None
    };
    let unchanged = match (&*slot, &desired) {
        (None, None) => true,
        (Some(server), Some(config)) if server.port == config.port => {
            // Same port: update the token in place instead of rebinding.
            if let Ok(mut token) = server.token.write() {
                if *token != config.token {
                    *token = config.token.clone();
                    crate::log_message("INFO", "control", "制御トークンを更新しました");
                }
            }
            true
        }
        _ => false,
    };
    if unchanged {
        return;
    }

    if let Some(server) = slot.take() {
        server.shutdown();
    }
    let Some(config) = desired else {
        crate::log_message("INFO", "control", "Stream Deck 連携を停止しました");
        return;
    };

    match start(app, &config) {
        Ok(server) => {
            crate::log_message(
                "INFO",
                "control",
                &format!(
                    "Stream Deck 連携を開始: http://127.0.0.1:{}{}",
                    server.port,
                    if server
                        .token
                        .read()
                        .map(|token| token.is_empty())
                        .unwrap_or(true)
                    {
                        ""
                    } else {
                        " (トークン認証あり)"
                    }
                ),
            );
            *slot = Some(server);
        }
        Err(error) => crate::log_message("ERROR", "control", &error),
    }
}

/// Stop the control server (used on app exit).
pub fn stop(app: &AppHandle) {
    let state = app.state::<AppState>();
    if let Ok(mut slot) = state.control.lock() {
        if let Some(server) = slot.take() {
            server.shutdown();
        }
    }
}

fn start(app: &AppHandle, config: &StreamDeckSettings) -> Result<ControlServer, String> {
    let addr = format!("127.0.0.1:{}", config.port);
    let listener = std::net::TcpListener::bind(&addr).map_err(|error| {
        format!("制御ポート {} を開けません: {error}", config.port)
    })?;
    let _ = listener.set_nonblocking(true);

    let token =
        std::sync::Arc::new(std::sync::RwLock::new(config.token.clone()));
    let port = config.port;
    let backend: std::sync::Arc<dyn ControlBackend> =
        std::sync::Arc::new(AppBackend {
            app: app.clone(),
            port,
        });
    let task_token = token.clone();
    let task = tauri::async_runtime::spawn(async move {
        serve(listener, task_token, backend).await;
    });

    Ok(ControlServer {
        port: config.port,
        token,
        task,
    })
}

async fn serve(
    listener: std::net::TcpListener,
    token: std::sync::Arc<std::sync::RwLock<String>>,
    backend: std::sync::Arc<dyn ControlBackend>,
) {
    let listener = match TcpListener::from_std(listener) {
        Ok(listener) => listener,
        Err(error) => {
            crate::log_message(
                "ERROR",
                "control",
                &format!("制御リスナーの初期化に失敗: {error}"),
            );
            return;
        }
    };
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let backend = backend.clone();
                let token = token.clone();
                tokio::spawn(async move {
                    let _ = handle_connection(backend, stream, token).await;
                });
            }
            Err(error) => {
                crate::log_message("WARN", "control", &format!("accept: {error}"));
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
        }
    }
}

async fn handle_connection(
    backend: std::sync::Arc<dyn ControlBackend>,
    mut stream: TcpStream,
    token: std::sync::Arc<std::sync::RwLock<String>>,
) -> std::io::Result<()> {
    let mut buffer = vec![0u8; 16 * 1024];
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        stream.read(&mut buffer),
    )
    .await;
    let Ok(Ok(count)) = read else {
        return Ok(());
    };
    if count == 0 {
        return Ok(());
    }
    let request = String::from_utf8_lossy(&buffer[..count]);
    let mut lines = request.lines();
    let Some(request_line) = lines.next() else {
        return Ok(());
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_ascii_uppercase();
    let target = parts.next().unwrap_or("/");

    let header_token = lines.clone().take(64).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case("x-jarvis-token") {
            Some(value.trim().to_string())
        } else {
            None
        }
    });

    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (target, None),
    };
    let query_token = query.and_then(|query| {
        query.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == "token").then(|| value.to_string())
        })
    });

    let expected_token = token
        .read()
        .map(|value| value.clone())
        .unwrap_or_default();
    if !expected_token.is_empty()
        && query_token.or(header_token).as_deref()
            != Some(expected_token.as_str())
    {
        return respond(
            &mut stream,
            "401 Unauthorized",
            "application/json",
            r#"{"ok":false,"error":"unauthorized"}"#,
        )
        .await;
    }

    if method == "OPTIONS" {
        return respond(&mut stream, "204 No Content", "text/plain", "").await;
    }

    let (status, content_type, body) = match path {
        "/" | "/index.html" => (
            "200 OK",
            "text/html",
            CONTROL_PAGE
                .replace("__PORT__", &backend.port().to_string())
                .replace("__TOKEN__", &expected_token),
        ),
        "/health" => ("200 OK", "application/json", "{\"ok\":true}".to_string()),
        "/status" => ("200 OK", "application/json", backend.status().to_string()),
        _ => {
            let action = path
                .strip_prefix("/action/")
                .or_else(|| path.strip_prefix("/actions/"));
            match action {
                Some(action) => {
                    let action = action.trim_end_matches('/');
                    if method != "GET" && method != "POST" {
                        (
                            "405 Method Not Allowed",
                            "application/json",
                            r#"{"ok":false,"error":"method not allowed"}"#.to_string(),
                        )
                    } else {
                        match backend.action(action) {
                            Ok(result) => (
                                "200 OK",
                                "application/json",
                                serde_json::json!({
                                    "ok": true,
                                    "action": action,
                                    "result": result,
                                    "state": backend.status(),
                                })
                                .to_string(),
                            ),
                            Err(error) => (
                                "400 Bad Request",
                                "application/json",
                                serde_json::json!({
                                    "ok": false,
                                    "action": action,
                                    "error": error,
                                })
                                .to_string(),
                            ),
                        }
                    }
                }
                None => (
                    "404 Not Found",
                    "application/json",
                    r#"{"ok":false,"error":"not found"}"#.to_string(),
                ),
            }
        }
    };

    respond(&mut stream, status, content_type, &body).await
}

fn status_json(app: &AppHandle) -> serde_json::Value {
    let settings = crate::commands::read_settings_from(app);
    let state = app.state::<AppState>();
    let (voice_state, voice_detail) = state
        .voice
        .lock()
        .map(|voice| (voice.state.clone(), voice.detail.clone()))
        .unwrap_or_else(|_| ("idle".to_string(), None));
    let hud_visible = app
        .get_webview_window("hud")
        .and_then(|window| window.is_visible().ok())
        .unwrap_or(false);
    let main_visible = app
        .get_webview_window("main")
        .and_then(|window| window.is_visible().ok())
        .unwrap_or(false);

    serde_json::json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "muted": !settings.tts.enabled,
        "handsFree": settings.stt.hands_free,
        "voiceState": voice_state,
        "voiceDetail": voice_detail,
        "listening": voice_state == "listening",
        "hudVisible": hud_visible,
        "mainVisible": main_visible,
        "hudPinned": settings.hud.pinned,
        "clickThrough": settings.hud.click_through,
    })
}

fn run_action(app: &AppHandle, action: &str) -> Result<String, String> {
    match action {
        "toggle_mute" => {
            let enabled = crate::commands::app::toggle_mute_impl(app)?;
            Ok(if enabled { "unmuted" } else { "muted" }.to_string())
        }
        "mute" | "mute_on" => {
            crate::commands::app::set_mute_impl(app, false)?;
            Ok("muted".to_string())
        }
        "unmute" | "mute_off" => {
            crate::commands::app::set_mute_impl(app, true)?;
            Ok("unmuted".to_string())
        }
        "toggle_hands_free" => {
            let state = app.state::<AppState>();
            let next = !crate::commands::read_settings(&state).stt.hands_free;
            crate::commands::app::set_hands_free_impl(app, &state, next)?;
            Ok(if next {
                "hands-free on"
            } else {
                "hands-free off"
            }
            .to_string())
        }
        "hands_free_on" | "hands_free" => {
            let state = app.state::<AppState>();
            crate::commands::app::set_hands_free_impl(app, &state, true)?;
            Ok("hands-free on".to_string())
        }
        "hands_free_off" => {
            let state = app.state::<AppState>();
            crate::commands::app::set_hands_free_impl(app, &state, false)?;
            Ok("hands-free off".to_string())
        }
        "voice_toggle" | "listen" => {
            crate::events::emit(app, crate::events::VOICE_TOGGLE, "toggle".to_string());
            Ok("voice toggled".to_string())
        }
        "toggle_hud" => {
            let visible = crate::commands::app::toggle_hud_window(app);
            Ok(if visible {
                "hud shown"
            } else {
                "hud hidden"
            }
            .to_string())
        }
        "show_main" => {
            crate::commands::app::show_main(app);
            Ok("main shown".to_string())
        }
        "toggle_main" => {
            crate::commands::app::toggle_main_window_impl(app);
            Ok("main toggled".to_string())
        }
        other => Err(format!("unknown action: {other}")),
    }
}

async fn respond(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Headers: *\r\n\
         Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await?;
    let _ = stream.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{serve, ControlBackend};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    #[tokio::test]
    async fn response_has_headers_and_body() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            super::respond(&mut stream, "200 OK", "application/json", "{\"ok\":true}")
                .await
                .unwrap();
        });

        let mut client = TcpStream::connect(addr).await.unwrap();
        client.write_all(b"GET /status HTTP/1.1\r\n\r\n").await.unwrap();
        let mut buffer = Vec::new();
        client.read_to_end(&mut buffer).await.unwrap();
        server.await.unwrap();

        let text = String::from_utf8(buffer).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(text.contains("Content-Type: application/json"));
        assert!(text.contains("Content-Length: 11"));
        assert!(text.ends_with("{\"ok\":true}"));
    }

    struct FakeBackend {
        port: u16,
        actions: Arc<Mutex<Vec<String>>>,
    }

    impl ControlBackend for FakeBackend {
        fn port(&self) -> u16 {
            self.port
        }

        fn status(&self) -> serde_json::Value {
            serde_json::json!({
                "ok": true,
                "muted": false,
                "handsFree": true,
                "hudVisible": true,
            })
        }

        fn action(&self, name: &str) -> Result<String, String> {
            if name == "unknown" {
                return Err(format!("unknown action: {name}"));
            }
            self.actions.lock().unwrap().push(name.to_string());
            Ok(format!("did {name}"))
        }
    }

    async fn http(port: u16, request: &str) -> String {
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client.write_all(request.as_bytes()).await.unwrap();
        let mut buffer = Vec::new();
        client.read_to_end(&mut buffer).await.unwrap();
        String::from_utf8_lossy(&buffer).to_string()
    }

    #[tokio::test]
    async fn server_routes_requests_and_enforces_token() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let actions = Arc::new(Mutex::new(Vec::new()));
        let backend: Arc<dyn ControlBackend> = Arc::new(FakeBackend {
            port,
            actions: actions.clone(),
        });
        let task = tokio::spawn(serve(
            listener,
            Arc::new(std::sync::RwLock::new("secret".to_string())),
            backend,
        ));

        let status = http(port, "GET /status?token=secret HTTP/1.1\r\n\r\n").await;
        assert!(status.starts_with("HTTP/1.1 200 OK"), "{status}");
        assert!(status.contains("\"muted\":false"), "{status}");

        let action = http(
            port,
            "POST /action/toggle_mute?token=secret HTTP/1.1\r\n\r\n",
        )
        .await;
        assert!(action.starts_with("HTTP/1.1 200 OK"), "{action}");
        assert!(action.contains("did toggle_mute"), "{action}");
        assert_eq!(actions.lock().unwrap().as_slice(), ["toggle_mute"]);

        let denied = http(port, "GET /status HTTP/1.1\r\n\r\n").await;
        assert!(denied.starts_with("HTTP/1.1 401"), "{denied}");

        let unknown =
            http(port, "GET /action/unknown?token=secret HTTP/1.1\r\n\r\n").await;
        assert!(unknown.starts_with("HTTP/1.1 400"), "{unknown}");

        let options = http(port, "OPTIONS /status HTTP/1.1\r\n\r\n").await;
        assert!(options.starts_with("HTTP/1.1 401"), "{options}");

        task.abort();
    }
}
