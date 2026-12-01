//! Per-model speed check.
//!
//! Every model the local endpoint exposes (Ollama tags, OpenAI `/v1/models`)
//! plus the configured Gemini model is measured with the same prompt, so the
//! numbers can be compared on the same machine.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tauri::AppHandle;

use crate::providers::gemini_key;
use crate::providers::openai_compat::{self, ChatTurn, ProviderConfig};

/// Fixed prompt so every model does the same work.
const BENCH_PROMPT: &str =
    "1から80までの数字を、カンマ区切りで一列に並べてください。説明は書かず、数字だけを出力してください。";
/// Enough for the listing to finish; keeps very slow models bounded.
const BENCH_MAX_TOKENS: u32 = 96;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchModel {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub model: String,
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchResult {
    pub id: String,
    pub kind: String,
    pub model: String,
    pub ok: bool,
    pub error: Option<String>,
    /// Time until the first streamed token (prompt processing + queueing).
    pub ttft_ms: i64,
    pub total_ms: i64,
    /// Streaming deltas, i.e. roughly the number of generated tokens.
    pub tokens: i64,
    pub chars: i64,
    /// Generation speed measured between the first and the last token.
    pub tok_per_sec: f64,
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

async fn json_at(url: &str) -> Option<Value> {
    let response = client().get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json::<Value>().await.ok()
}

async fn ollama_model_names(base: &str) -> Vec<String> {
    let Some(payload) = json_at(&format!("{base}/api/tags")).await else {
        return Vec::new();
    };
    payload
        .get("models")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

async fn openai_model_names(base: &str) -> Vec<String> {
    let Some(payload) = json_at(&format!("{base}/v1/models")).await else {
        return Vec::new();
    };
    payload
        .get("data")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("id").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Names from both the Ollama tag list and the OpenAI model list.
async fn names_for(base: &str) -> Vec<String> {
    let mut names = ollama_model_names(base).await;
    for name in openai_model_names(base).await {
        if !names.iter().any(|value| value == &name) {
            names.push(name);
        }
    }
    names
}

/// Models that can be measured right now: both local runtimes plus Gemini.
#[tauri::command]
pub async fn list_bench_models(app: AppHandle) -> Result<Vec<BenchModel>, String> {
    let settings = crate::commands::read_settings_from(&app);
    let ollama_base = settings
        .providers
        .ollama_base_url
        .trim_end_matches('/')
        .to_string();
    let llama_base = settings
        .providers
        .llama_base_url
        .trim_end_matches('/')
        .to_string();

    let mut models: Vec<BenchModel> = Vec::new();

    for name in names_for(&ollama_base).await {
        models.push(BenchModel {
            id: format!("ollama:{name}"),
            kind: "ollama".into(),
            label: name.clone(),
            model: name,
            base_url: format!("{ollama_base}/v1"),
        });
    }
    // Both settings may point at the same server; avoid duplicate rows.
    if llama_base != ollama_base {
        for name in names_for(&llama_base).await {
            models.push(BenchModel {
                id: format!("llama:{name}"),
                kind: "llama".into(),
                label: name.clone(),
                model: name,
                base_url: format!("{llama_base}/v1"),
            });
        }
    }
    if gemini_key(&app).is_some() {
        let model = settings.providers.gemini_model.clone();
        models.push(BenchModel {
            id: format!("gemini:{model}"),
            kind: "gemini".into(),
            label: model.clone(),
            model,
            base_url: settings.providers.gemini_base_url.clone(),
        });
    }

    Ok(models)
}

/// Run the fixed prompt once and report latency plus generation speed.
#[tauri::command]
pub async fn bench_model(
    app: AppHandle,
    id: String,
    kind: String,
    model: String,
    base_url: String,
) -> Result<BenchResult, String> {
    let api_key = if kind == "gemini" {
        Some(gemini_key(&app).ok_or_else(|| "Gemini の API キーが未設定です".to_string())?)
    } else {
        None
    };

    let cfg = ProviderConfig {
        id: "bench",
        label: "bench",
        base_url,
        api_key,
        model: model.clone(),
        temperature: 0.0,
        // Thinking models would spend the whole budget thinking; measure the
        // answer itself so the numbers stay comparable between models.
        reasoning_effort: (kind == "ollama").then(|| "none".to_string()),
    };

    let messages: Vec<Value> = vec![ChatTurn::new("user", BENCH_PROMPT).to_value()];
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    // (first token at, last token at, deltas, characters)
    let stats = Arc::new(Mutex::new((
        None::<Instant>,
        None::<Instant>,
        0i64,
        0i64,
    )));

    let outcome = {
        let stats = Arc::clone(&stats);
        openai_compat::stream_request(
            &cfg,
            &messages,
            None,
            Some(BENCH_MAX_TOKENS),
            &cancel,
            move |delta| {
                if delta.is_empty() {
                    return;
                }
                let now = Instant::now();
                if let Ok(mut guard) = stats.lock() {
                    if guard.0.is_none() {
                        guard.0 = Some(now);
                    }
                    guard.1 = Some(now);
                    guard.2 += 1;
                    guard.3 += delta.chars().count() as i64;
                }
            },
        )
        .await
    };

    let total_ms = started.elapsed().as_millis() as i64;
    let (first, last, tokens, chars) = stats
        .lock()
        .map(|guard| *guard)
        .unwrap_or((None, None, 0, 0));

    let error = outcome.err().map(|failure| failure.message());
    let ttft_ms = first
        .map(|time| time.saturating_duration_since(started).as_millis() as i64)
        .unwrap_or(0);

    // Time between the first and the last token is pure generation time; it
    // excludes prompt processing, which the first-token latency reports.
    let tok_per_sec = match (first, last) {
        (Some(start), Some(end)) if tokens > 1 => {
            let seconds = end.saturating_duration_since(start).as_secs_f64();
            if seconds > 0.0 {
                (tokens - 1) as f64 / seconds
            } else {
                0.0
            }
        }
        _ if tokens > 0 && total_ms > 0 => tokens as f64 / (total_ms as f64 / 1000.0),
        _ => 0.0,
    };

    Ok(BenchResult {
        id,
        kind,
        model,
        ok: error.is_none() && chars > 0,
        error,
        ttft_ms,
        total_ms,
        tokens,
        chars,
        tok_per_sec,
    })
}
