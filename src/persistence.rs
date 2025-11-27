use chrono::{DateTime, Local};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const AUTOSAVE_FILENAME: &str = "autosave.json";
const PREFS_FILENAME: &str = "preferences.json";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AutosaveSnapshot {
    pub title: String,
    pub content: String,
    pub saved_at: DateTime<Local>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistedPreferences {
    pub last_path: Option<PathBuf>,
    pub window_width: Option<i32>,
    pub window_height: Option<i32>,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    pub prefers_dark: Option<bool>,
    pub text_scale: Option<f64>,
}

fn project_dir() -> Option<PathBuf> {
    ProjectDirs::from("com", "github", "quicknote")
        .map(|dirs| dirs.config_dir().to_path_buf())
}

pub fn save_autosave(title: &str, content: &str) -> std::io::Result<()> {
    if let Some(dir) = project_dir() {
        fs::create_dir_all(&dir)?;
        let snapshot = AutosaveSnapshot {
            title: title.to_string(),
            content: content.to_string(),
            saved_at: Local::now(),
        };
        let path = dir.join(AUTOSAVE_FILENAME);
        let data = serde_json::to_vec_pretty(&snapshot)?;
        fs::write(path, data)?;
    }
    Ok(())
}

pub fn load_autosave() -> Option<AutosaveSnapshot> {
    let dir = project_dir()?;
    let path = dir.join(AUTOSAVE_FILENAME);
    let data = fs::read(path).ok()?;
    serde_json::from_slice(&data).ok()
}

pub fn clear_autosave() {
    if let Some(dir) = project_dir() {
        let _ = fs::remove_file(dir.join(AUTOSAVE_FILENAME));
    }
}

pub fn save_preferences(prefs: &PersistedPreferences) -> std::io::Result<()> {
    if let Some(dir) = project_dir() {
        fs::create_dir_all(&dir)?;
        let path = dir.join(PREFS_FILENAME);
        let data = serde_json::to_vec_pretty(prefs)?;
        fs::write(path, data)?;
    }
    Ok(())
}

pub fn load_preferences() -> PersistedPreferences {
    if let Some(dir) = project_dir() {
        if let Ok(data) = fs::read(dir.join(PREFS_FILENAME)) {
            if let Ok(prefs) = serde_json::from_slice(&data) {
                return prefs;
            }
        }
    }
    PersistedPreferences::default()
}
