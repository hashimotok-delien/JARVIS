use rusqlite::Connection;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::speech::worker::SpeechWorker;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSnapshot {
    pub state: String,
    pub detail: Option<String>,
}

impl Default for VoiceSnapshot {
    fn default() -> Self {
        Self {
            state: "idle".into(),
            detail: None,
        }
    }
}

pub struct AppState {
    pub db: Mutex<Connection>,
    pub cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub voice: Mutex<VoiceSnapshot>,
    pub quitting: AtomicBool,
    pub data_dir: PathBuf,
    /// Version that ran before this launch (set when the app was upgraded).
    pub previous_version: Mutex<Option<String>>,
    /// Pending tool approvals awaiting a user decision.
    pub approvals: Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>,
    /// Last time the HUD moved/resized, used to debounce persistence.
    pub hud_dirty: Mutex<Option<std::time::Instant>>,
    /// Long-lived speech.cpp worker that keeps the recognizer loaded.
    pub asr_worker: Mutex<Option<SpeechWorker>>,
    /// Services spawned by JARVIS (owned) keyed by configured name.
    pub services: Mutex<HashMap<String, std::process::Child>>,
    /// Whether the HUD is currently in click-through mode (cached for the
    /// hit-test loop so it never has to read the database).
    pub hud_click_through: AtomicBool,
    /// Interactive HUD rectangles reported by the webview.
    pub hud_hit_regions: Mutex<Vec<crate::models::HudHitRect>>,
    /// The ignore-cursor-events value last pushed to the HUD window.
    pub hud_ignore_applied: AtomicBool,
    /// Loopback control server for Stream Deck / automation.
    pub control: Mutex<Option<crate::control::ControlServer>>,
}

impl AppState {
    pub fn new(conn: Connection, data_dir: PathBuf) -> Self {
        Self {
            db: Mutex::new(conn),
            cancels: Mutex::new(HashMap::new()),
            voice: Mutex::new(VoiceSnapshot::default()),
            quitting: AtomicBool::new(false),
            data_dir,
            previous_version: Mutex::new(None),
            approvals: Mutex::new(HashMap::new()),
            hud_dirty: Mutex::new(None),
            asr_worker: Mutex::new(None),
            services: Mutex::new(HashMap::new()),
            hud_click_through: AtomicBool::new(false),
            hud_hit_regions: Mutex::new(Vec::new()),
            hud_ignore_applied: AtomicBool::new(false),
            control: Mutex::new(None),
        }
    }
}
