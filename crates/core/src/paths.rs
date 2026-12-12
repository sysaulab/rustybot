//! Central cache locations. Everything durable lives under `~/.rustybot` by
//! default; each path has an environment override for tests and packaging.

use std::path::{Path, PathBuf};

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
}

pub fn rustybot_dir() -> PathBuf {
    home_dir()
        .map(|home| home.join(".rustybot"))
        .unwrap_or_else(|| PathBuf::from(".rustybot"))
}

/// Local embedding/ONNX weights. Metered-friendly: once present, never
/// re-download.
pub fn weights_dir() -> PathBuf {
    std::env::var_os("RUSTYBOT_WEIGHTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rustybot_dir().join("weights"))
}

/// Exact generation-model tokenizer files.
pub fn tokenizers_dir() -> PathBuf {
    std::env::var_os("RUSTYBOT_TOKENIZER_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rustybot_dir().join("tokenizers"))
}

/// Persistent per-tenant stores for the desktop app.
pub fn data_dir() -> PathBuf {
    std::env::var_os("RUSTYBOT_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rustybot_dir().join("data"))
}

/// Runtime files (socket, pid).
pub fn run_dir() -> PathBuf {
    std::env::var_os("RUSTYBOT_RUN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rustybot_dir().join("run"))
}

pub fn logs_dir() -> PathBuf {
    std::env::var_os("RUSTYBOT_LOG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rustybot_dir().join("logs"))
}

pub fn settings_path() -> PathBuf {
    std::env::var_os("RUSTYBOT_SETTINGS")
        .map(PathBuf::from)
        .unwrap_or_else(|| rustybot_dir().join("settings.json"))
}

pub fn socket_path() -> PathBuf {
    std::env::var_os("RUSTYBOT_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| run_dir().join("rustybot.sock"))
}

pub fn db_path(tenant_name: &str) -> PathBuf {
    data_dir().join(tenant_name).join("db.redb")
}

pub fn ensure_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)
}
