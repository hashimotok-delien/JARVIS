//! Provider resolution with fallback order and the streaming orchestrator.

pub mod agent;
pub mod complete;
pub mod openai_compat;
pub mod opencode;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use tauri::{AppHandle, Manager};

use crate::db;
use crate::events::{self, ChatDone, ChatError, ChatProvider};
use crate::models::{Message, Settings};
use crate::state::AppState;

pub use openai_compat::{ChatTurn, ProviderConfig, StreamFailure};

pub fn secret_key(app: &AppHandle, key: &str) -> Option<String> {
    let state = app.state::<AppState>();
    let conn = state.db.lock().ok()?;
    db::get_secret(&conn, key)
}

pub fn gemini_key(app: &AppHandle) -> Option<String> {
    secret_key(app, "gemini_api_key")
}

/// The local runtime selected in settings.
///
/// Returns `(root url without /v1, model, label)` for the `"ollama"` provider
/// slot, which can point at either an Ollama server or a llama.cpp server.
pub fn local_endpoint(settings: &Settings) -> (String, String, &'static str) {
    if settings.providers.local_engine == "llama" {
        (
            settings.providers.llama_base_url.clone(),
            settings.providers.llama_model.clone(),
            "llama.cpp",
        )
    } else {
        (
            settings.providers.ollama_base_url.clone(),
            settings.providers.ollama_model.clone(),
            "Ollama",
        )
    }
}

/// Returns why the Gemini slot cannot work, or `None` when it looks sane.
///
/// Local runtimes use tags the Gemini API never accepts (`qwen3.8:latest`) or
/// GGUF file names. Pasting one into the Gemini model field used to produce a
/// confusing `404 ... models/qwen3.8:latest is not found for API version
/// v1main` on every request, with no hint about the real cause.
pub fn gemini_model_issue(settings: &Settings) -> Option<String> {
    let model = settings.providers.gemini_model.trim();
    if model.is_empty() {
        return Some("Gemini モデル名が未設定です（例: gemini-2.5-flash）".into());
    }
    let lowered = model.to_ascii_lowercase();
    let local_tag = model.contains(':') || lowered.ends_with(".gguf");
    let copied_from_local = [
        settings.providers.ollama_model.as_str(),
        settings.providers.llama_model.as_str(),
    ]
    .iter()
    .any(|local| {
        let local = local.trim();
        !local.is_empty() && local.eq_ignore_ascii_case(model)
    });
    (local_tag || copied_from_local).then(|| {
        format!(
            "ローカル用のモデル名が Gemini に設定されています: {model}\
             （Gemini は gemini-* のみ。例: gemini-2.5-flash）"
        )
    })
}

/// Heuristic: short, conversational prompts can run locally; long or
/// analysis-heavy prompts benefit from the cloud model.
fn prefer_local(text: &str) -> bool {
    let length = text.chars().count();
    if length > 140 {
        return false;
    }
    const HEAVY: &[&str] = &[
        "コード", "実装", "設計", "比較", "調査", "分析", "論文", "翻訳", "要約",
        "program", "explain", "analyze", "compare", "code", "design",
    ];
    let lowered = text.to_lowercase();
    !HEAVY.iter().any(|word| lowered.contains(word))
}

pub fn resolve_providers(
    app: &AppHandle,
    settings: &Settings,
    probe: Option<&str>,
    force_local: bool,
) -> Vec<ProviderConfig> {
    let key = gemini_key(app);
    let opencode_key = secret_key(app, "opencode_api_key");
    let heavy = probe.map(|text| !prefer_local(text)).unwrap_or(false);

    let mut order = settings.providers.order.clone();
    if settings.providers.auto_route || force_local {
        if probe.is_some() {
            // 0 = best. Voice turns always prefer the local model.
            order.sort_by_key(|id| {
                let id = id.as_str();
                if force_local {
                    match id {
                        "ollama" => 0u8,
                        "opencode" => 1,
                        "gemini" => 2,
                        _ => 3,
                    }
                } else if heavy {
                    match id {
                        "opencode" => 0u8,
                        "gemini" => 1,
                        "ollama" => 2,
                        _ => 3,
                    }
                } else {
                    match id {
                        "ollama" => 0u8,
                        "opencode" => 1,
                        "gemini" => 2,
                        _ => 3,
                    }
                }
            });
        }
    }

    order
        .iter()
        .filter_map(|id| match id.as_str() {
            "gemini" => Some(ProviderConfig {
                id: "gemini",
                label: "Gemini",
                base_url: settings.providers.gemini_base_url.clone(),
                api_key: key.clone(),
                model: settings.providers.gemini_model.clone(),
                temperature: settings.temperature,
                reasoning_effort: None,
            }),
            "ollama" => {
                let (base, model, label) = local_endpoint(settings);
                Some(ProviderConfig {
                    id: "ollama",
                    label,
                    base_url: format!("{}/v1", base),
                    api_key: None,
                    model,
                    temperature: settings.temperature,
                    // llama.cpp does not take `reasoning_effort`.
                    reasoning_effort: if settings.providers.local_engine == "llama" {
                        None
                    } else {
                        Some(settings.providers.ollama_reasoning_effort.clone())
                    },
                })
            }
            "opencode" => Some(ProviderConfig {
                id: "opencode",
                label: "OpenCode",
                base_url: settings.providers.opencode_base_url.clone(),
                api_key: opencode_key.clone(),
                model: if heavy {
                    settings.providers.opencode_heavy_model.clone()
                } else {
                    settings.providers.opencode_model.clone()
                },
                temperature: settings.temperature,
                reasoning_effort: None,
            }),
            _ => None,
        })
        .collect()
}

pub struct StreamContext {
    pub request_id: String,
    pub thread_id: String,
    pub message_id: String,
    pub turns: Vec<ChatTurn>,
    /// Voice-originated requests should use the local model first.
    pub prefer_local: bool,
}

fn persist_assistant(
    app: &AppHandle,
    ctx: &StreamContext,
    content: &str,
    provider: &str,
    model: &str,
    error: Option<String>,
) {
    let state = app.state::<AppState>();
    let Ok(conn) = state.db.lock() else {
        return;
    };
    let message = Message {
        id: ctx.message_id.clone(),
        thread_id: ctx.thread_id.clone(),
        role: "assistant".into(),
        content: content.to_string(),
        created_at: db::now_ms(),
        provider: Some(provider.to_string()),
        model: Some(model.to_string()),
        error,
    };
    if let Err(error) = db::insert_message(&conn, &message) {
        crate::log_message(
            "ERROR",
            "database",
            &format!("persist assistant message: {error}"),
        );
    }
    if let Err(error) = db::touch_thread(&conn, &ctx.thread_id) {
        crate::log_message(
            "ERROR",
            "database",
            &format!("update thread timestamp: {error}"),
        );
    }
}

fn record_usage(
    app: &AppHandle,
    thread_id: &str,
    provider: &str,
    model: &str,
    latency_ms: i64,
    characters: i64,
) {
    let state = app.state::<AppState>();
    let Ok(conn) = state.db.lock() else {
        return;
    };
    if let Err(error) = db::record_usage(&conn, thread_id, provider, model, latency_ms, characters) {
        crate::log_message("ERROR", "usage", &format!("record usage: {error}"));
    }
}

pub async fn run(app: AppHandle, ctx: StreamContext, settings: Settings, cancel: Arc<AtomicBool>) {
    let probe = ctx
        .turns
        .iter()
        .rev()
        .find(|turn| turn.role == "user")
        .map(|turn| turn.content.clone());
    let providers = resolve_providers(
        &app,
        &settings,
        probe.as_deref(),
        ctx.prefer_local,
    );

    if providers.is_empty() {
        let error =
            "利用可能なプロバイダがありません。設定で API キーまたは Ollama を確認してください。";
        persist_assistant(&app, &ctx, "", "none", "none", Some(error.into()));
        events::emit(
            &app,
            events::CHAT_ERROR,
            ChatError {
                request_id: ctx.request_id.clone(),
                thread_id: ctx.thread_id.clone(),
                message_id: ctx.message_id.clone(),
                error: error.into(),
                provider: None,
            },
        );
        return;
    }

    // Gemini without a key — or with a local model name pasted into its model
    // field — would always fail; skip it with a reason instead of a bare 404.
    let gemini_issue = gemini_model_issue(&settings);
    let mut candidates: Vec<ProviderConfig> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for provider in providers {
        // A local `opencode web` server needs no key, so only Gemini is
        // skipped when the key is missing.
        if provider.id == "gemini" {
            if provider.api_key.is_none() {
                skipped.push(format!(
                    "{} の API キーが未設定のためスキップ",
                    provider.label
                ));
                continue;
            }
            if let Some(issue) = &gemini_issue {
                skipped.push(format!("{}: {issue}", provider.label));
                continue;
            }
        }
        candidates.push(provider);
    }

    if candidates.is_empty() {
        let error = if skipped.is_empty() {
            "利用可能なプロバイダがありません。設定で API キーを確認してください。".to_string()
        } else {
            skipped.join(" / ")
        };
        persist_assistant(&app, &ctx, "", "none", "none", Some(error.clone()));
        events::emit(
            &app,
            events::CHAT_ERROR,
            ChatError {
                request_id: ctx.request_id.clone(),
                thread_id: ctx.thread_id.clone(),
                message_id: ctx.message_id.clone(),
                error,
                provider: None,
            },
        );
        return;
    }

    let mut failures: Vec<String> = skipped;

    for (index, provider) in candidates.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            events::emit(
                &app,
                events::CHAT_ERROR,
                ChatError {
                    request_id: ctx.request_id.clone(),
                    thread_id: ctx.thread_id.clone(),
                    message_id: ctx.message_id.clone(),
                    error: "生成を停止しました".into(),
                    provider: None,
                },
            );
            return;
        }

        events::emit(
            &app,
            events::CHAT_PROVIDER,
            ChatProvider {
                request_id: ctx.request_id.clone(),
                thread_id: ctx.thread_id.clone(),
                provider: provider.label.to_string(),
                model: provider.model.clone(),
                reason: if index == 0 {
                    None
                } else {
                    failures.last().cloned()
                },
            },
        );

        let started = Instant::now();
        let mut content = String::new();

        let result = agent::run_stream(&app, &ctx, provider, &settings, &cancel, &mut content).await;

        match result {
            Ok(()) => {
                persist_assistant(&app, &ctx, &content, provider.id, &provider.model, None);
                record_usage(&app, &ctx.thread_id, provider.id, &provider.model, started.elapsed().as_millis() as i64, content.chars().count() as i64);
                crate::commands::memory::after_reply(&app, &ctx.thread_id, &settings);
                events::emit(
                    &app,
                    events::CHAT_DONE,
                    ChatDone {
                        request_id: ctx.request_id.clone(),
                        thread_id: ctx.thread_id.clone(),
                        message_id: ctx.message_id.clone(),
                        content: content.clone(),
                        provider: provider.label.to_string(),
                        model: provider.model.clone(),
                        latency_ms: started.elapsed().as_millis() as i64,
                        stopped: false,
                    },
                );
                return;
            }
            Err(StreamFailure::Cancelled) => {
                persist_assistant(&app, &ctx, &content, provider.id, &provider.model, None);
                events::emit(
                    &app,
                    events::CHAT_DONE,
                    ChatDone {
                        request_id: ctx.request_id.clone(),
                        thread_id: ctx.thread_id.clone(),
                        message_id: ctx.message_id.clone(),
                        content: content.clone(),
                        provider: provider.label.to_string(),
                        model: provider.model.clone(),
                        latency_ms: started.elapsed().as_millis() as i64,
                        stopped: true,
                    },
                );
                return;
            }
            Err(failure) => {
                crate::log_message(
                    "WARN",
                    "provider",
                    &format!(
                        "{} model={} failed: {}",
                        provider.label,
                        provider.model,
                        failure.message()
                    ),
                );
                failures.push(format!("{}: {}", provider.label, failure.message()));
            }
        }
    }

    let error = failures.join(" / ");
    persist_assistant(
        &app,
        &ctx,
        "",
        candidates.last().map(|p| p.id).unwrap_or("none"),
        candidates
            .last()
            .map(|p| p.model.as_str())
            .unwrap_or("none"),
        Some(error.clone()),
    );
    events::emit(
        &app,
        events::CHAT_ERROR,
        ChatError {
            request_id: ctx.request_id.clone(),
            thread_id: ctx.thread_id.clone(),
            message_id: ctx.message_id.clone(),
            error,
            provider: None,
        },
    );
}
