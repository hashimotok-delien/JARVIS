//! OpenCode native API (`opencode web` / `opencode serve`).
//!
//! The server has no OpenAI-compatible `/chat/completions`: unknown routes
//! fall through to its SPA and answer with HTML. We use the stateless
//! one-shot `POST /api/experimental/generate/text` instead of the session
//! API, because a session runs OpenCode's own agent (file edits, shell
//! commands and its own permission prompts) that JARVIS does not manage.

use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::openai_compat::{ChatTurn, ProviderConfig, Reply, StreamFailure};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

fn client() -> Result<reqwest::Client, StreamFailure> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|error| StreamFailure::Network(error.to_string()))
}

fn endpoint(cfg: &ProviderConfig, path: &str) -> String {
    let base = cfg.base_url.trim_end_matches('/');
    format!("{base}{path}")
}

fn excerpt(value: &str, max: usize) -> String {
    let trimmed = value.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_string();
    }
    let head: String = trimmed.chars().take(max).collect();
    format!("{head}…")
}

fn looks_like_html(body: &str) -> bool {
    let head: String = body
        .trim_start()
        .chars()
        .take(64)
        .collect::<String>()
        .to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html")
}

fn html_hint(cfg: &ProviderConfig) -> StreamFailure {
    StreamFailure::Http(format!(
        "OpenCode のAPIが見つかりません（{}）。`opencode` サーバーの URL を Base URL に \
         設定してください（例: http://127.0.0.1:3000）。別ポートの独自APIサーバーでは\
         動作しません。",
        cfg.base_url
    ))
}

fn map_status(status: reqwest::StatusCode, raw: &str) -> StreamFailure {
    let detail = excerpt(raw, 240);
    match status.as_u16() {
        401 | 403 => StreamFailure::Auth(detail),
        429 => StreamFailure::RateLimited(detail),
        _ => StreamFailure::Http(format!("{status} {detail}")),
    }
}

/// Flatten JARVIS turns into the single `prompt` string the endpoint takes.
///
/// The endpoint is stateless, so the conversation JARVIS already holds is
/// serialised into the prompt instead of relying on a server-side session.
fn flatten(turns: &[ChatTurn]) -> String {
    let mut prompt = String::new();
    for turn in turns {
        if turn.content.trim().is_empty() {
            continue;
        }
        let label = match turn.role.as_str() {
            "system" => "【システム】",
            "assistant" => "【アシスタント】",
            _ => "【ユーザー】",
        };
        prompt.push_str(label);
        prompt.push('\n');
        prompt.push_str(turn.content.trim());
        prompt.push_str("\n\n");
    }
    prompt.trim_end().to_string()
}

/// `provider/model` is used as-is; a bare id is looked up in `GET /api/model`.
/// Returning `None` means "let the server use its default model".
async fn model_ref(
    client: &reqwest::Client,
    cfg: &ProviderConfig,
) -> Option<Value> {
    let configured = cfg.model.trim();
    if configured.is_empty() {
        return None;
    }
    if let Some((provider, id)) = configured.split_once('/') {
        if !provider.is_empty() && !id.is_empty() {
            return Some(json!({ "providerID": provider, "id": id }));
        }
    }

    let mut request = client.get(endpoint(cfg, "/api/model"));
    if let Some(key) = cfg.api_key.as_deref() {
        request = request.bearer_auth(key);
    }
    let response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let payload: Value = response.json().await.ok()?;
    let items = payload.get("data")?.as_array()?;
    let hit = items.iter().find(|item| {
        ["id", "modelID", "name"].iter().any(|field| {
            item.get(*field)
                .and_then(Value::as_str)
                .is_some_and(|value| value == configured)
        })
    });
    let Some(hit) = hit else {
        // An unknown id would otherwise fall back to the server default
        // silently, which looks like "the model I typed is being used".
        crate::log_message(
            "WARN",
            "provider",
            &format!(
                "opencode: モデル '{configured}' は /api/model にありません（サーバー既定を使用）"
            ),
        );
        return None;
    };
    let provider = hit.get("providerID")?.as_str()?;
    let id = hit
        .get("id")
        .and_then(Value::as_str)
        .or_else(|| hit.get("modelID").and_then(Value::as_str))?;
    Some(json!({ "providerID": provider, "id": id }))
}

/// Outcome of trying the stateless one-shot endpoint.
enum Attempt {
    Ok(String),
    /// The server has no such route (404, or its SPA fallback page).
    Missing,
    Failed(StreamFailure),
}

/// Newer builds expose a stateless one-shot endpoint. Older ones do not, and
/// answer unknown `/api` routes with their SPA index page.
async fn post_stateless(
    client: &reqwest::Client,
    cfg: &ProviderConfig,
    prompt: &str,
    model: Option<&Value>,
) -> Attempt {
    let mut body = json!({ "prompt": prompt });
    if let Some(model) = model {
        body["model"] = model.clone();
    }

    let mut request = client
        .post(endpoint(cfg, "/api/experimental/generate/text"))
        .json(&body);
    if let Some(key) = cfg.api_key.as_deref() {
        request = request.bearer_auth(key);
    }

    let response = match request.send().await {
        Ok(response) => response,
        Err(error) => return Attempt::Failed(StreamFailure::Network(error.to_string())),
    };
    let status = response.status();
    let raw = response.text().await.unwrap_or_default();

    if looks_like_html(&raw) || status.as_u16() == 404 {
        return Attempt::Missing;
    }
    if !status.is_success() {
        return Attempt::Failed(map_status(status, &raw));
    }

    let Ok(payload) = serde_json::from_str::<Value>(&raw) else {
        return Attempt::Failed(StreamFailure::Http(format!(
            "応答を解釈できません: {}",
            excerpt(&raw, 240)
        )));
    };
    if let Some(error) = payload.get("error") {
        return Attempt::Failed(StreamFailure::Http(excerpt(&error.to_string(), 240)));
    }

    let text = payload
        .pointer("/data/text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if text.is_empty() {
        return Attempt::Failed(StreamFailure::Http(
            "空の応答が返りました（モデルの設定を確認してください）".into(),
        ));
    }
    Attempt::Ok(text)
}

/// Fallback for servers that only expose the session API: create a throwaway
/// session, send one message, then delete it. The session runs OpenCode's own
/// `build` agent server-side, so tool use is possible; the prompt already
/// carries the whole JARVIS conversation (the endpoint is stateless for us).
async fn post_session(
    client: &reqwest::Client,
    cfg: &ProviderConfig,
    prompt: &str,
    model: Option<&Value>,
) -> Result<String, StreamFailure> {
    let mut create = json!({ "title": "JARVIS" });
    if let Some(model) = model {
        create["model"] = model.clone();
    }
    let mut request = client.post(endpoint(cfg, "/session")).json(&create);
    if let Some(key) = cfg.api_key.as_deref() {
        request = request.bearer_auth(key);
    }

    let response = request
        .send()
        .await
        .map_err(|error| StreamFailure::Network(error.to_string()))?;
    let status = response.status();
    let raw = response.text().await.unwrap_or_default();
    if looks_like_html(&raw) || status.as_u16() == 404 {
        return Err(html_hint(cfg));
    }
    if !status.is_success() {
        return Err(map_status(status, &raw));
    }
    let session_id = serde_json::from_str::<Value>(&raw)
        .ok()
        .and_then(|payload| payload.get("id").and_then(Value::as_str).map(str::to_string))
        .ok_or_else(|| {
            StreamFailure::Http(format!(
                "セッションを作成できません: {}",
                excerpt(&raw, 200)
            ))
        })?;

    let mut body = json!({
        "parts": [{ "type": "text", "text": prompt }],
    });
    if let Some(model) = model {
        let provider = model.get("providerID").cloned().unwrap_or(Value::Null);
        let id = model.get("id").cloned().unwrap_or(Value::Null);
        body["model"] = json!({ "providerID": provider, "modelID": id });
    }

    let mut request = client
        .post(endpoint(cfg, &format!("/session/{session_id}/message")))
        .json(&body);
    if let Some(key) = cfg.api_key.as_deref() {
        request = request.bearer_auth(key);
    }

    let result = async {
        let response = request
            .send()
            .await
            .map_err(|error| StreamFailure::Network(error.to_string()))?;
        let status = response.status();
        let raw = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(map_status(status, &raw));
        }
        let payload: Value = serde_json::from_str(&raw).map_err(|_| {
            StreamFailure::Http(format!("応答を解釈できません: {}", excerpt(&raw, 200)))
        })?;
        if let Some(error) = payload.get("error") {
            return Err(StreamFailure::Http(excerpt(&error.to_string(), 240)));
        }
        let text = payload
            .get("parts")
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|part| part.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err(StreamFailure::Http(
                "空の応答が返りました（モデルの設定を確認してください）".into(),
            ));
        }
        Ok(text)
    }
    .await;

    // Throwaway: never leave the session behind.
    let mut cleanup = client.delete(endpoint(cfg, &format!("/session/{session_id}")));
    if let Some(key) = cfg.api_key.as_deref() {
        cleanup = cleanup.bearer_auth(key);
    }
    let _ = cleanup.send().await;

    result
}

async fn post_text(
    cfg: &ProviderConfig,
    prompt: &str,
) -> Result<String, StreamFailure> {
    let client = client()?;
    let model = model_ref(&client, cfg).await;

    match post_stateless(&client, cfg, prompt, model.as_ref()).await {
        Attempt::Ok(text) => Ok(text),
        Attempt::Failed(error) => Err(error),
        Attempt::Missing => {
            crate::log_message(
                "INFO",
                "provider",
                &format!(
                    "opencode: /api/experimental/generate/text が無いためセッションAPIへ切り替え ({})",
                    cfg.base_url
                ),
            );
            post_session(&client, cfg, prompt, model.as_ref()).await
        }
    }
}

/// Single completion used for summaries, digests and memory extraction.
pub async fn complete(
    cfg: &ProviderConfig,
    system: &str,
    user: &str,
) -> Result<String, String> {
    let prompt = flatten(&[
        ChatTurn::new("system", system),
        ChatTurn::new("user", user),
    ]);
    post_text(cfg, &prompt)
        .await
        .map_err(|error| error.message())
}

/// Chat turn. The endpoint returns the whole answer at once, so the result
/// is emitted as a single delta and tool calls are not available.
pub async fn stream<F>(
    cfg: &ProviderConfig,
    turns: &[ChatTurn],
    cancel: &AtomicBool,
    mut on_delta: F,
) -> Result<Reply, StreamFailure>
where
    F: FnMut(&str),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(StreamFailure::Cancelled);
    }

    let text = post_text(cfg, &flatten(turns)).await?;

    if cancel.load(Ordering::Relaxed) {
        return Err(StreamFailure::Cancelled);
    }
    on_delta(&text);
    Ok(Reply {
        content: text,
        tool_calls: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatten_labels_every_role() {
        let turns = vec![
            ChatTurn::new("system", "あなたはJARVISです"),
            ChatTurn::new("user", "こんにちは"),
            ChatTurn::new("assistant", "はい"),
        ];
        let prompt = flatten(&turns);

        assert!(prompt.starts_with("【システム】\nあなたはJARVISです"));
        assert!(prompt.contains("【ユーザー】\nこんにちは"));
        assert!(prompt.contains("【アシスタント】\nはい"));
    }

    #[test]
    fn flatten_skips_empty_turns() {
        let turns = vec![
            ChatTurn::new("user", "  "),
            ChatTurn::new("user", "本文"),
        ];
        assert_eq!(flatten(&turns), "【ユーザー】\n本文");
    }

    #[test]
    fn html_is_detected() {
        assert!(looks_like_html("  <!doctype html><html>"));
        assert!(looks_like_html("<HTML lang=\"en\">"));
        assert!(!looks_like_html("{\"data\":{\"text\":\"ok\"}}"));
    }
}
