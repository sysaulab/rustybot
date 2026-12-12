//! Engine settings, persisted non-secret configuration, and settings patches.
//!
//! The API key is deliberately not part of the persisted file; the desktop app
//! keeps it in Keychain and sends it to the helper, which holds it in memory.

use crate::ids::SessionId;
use crate::paths;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SETTINGS_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbedderKind {
    #[default]
    Fast,
    Hash,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema_version: u16,
    pub base_url: String,
    pub model: String,
    pub context_window: usize,
    pub compact_at_ratio: f32,
    pub compact_to_ratio: f32,
    pub max_tokens: u32,
    pub temperature: Option<f32>,
    pub reasoning_effort: Option<String>,
    pub timeout_secs: u64,
    pub tokenizer: String,
    /// The assistant's display name, rendered into the system prompt.
    #[serde(default = "crate::prompt::default_bot_name")]
    pub bot_name: String,
    /// The editable system prompt template; `{bot_name}` is replaced at turn start.
    #[serde(default = "crate::prompt::default_system_prompt_template")]
    pub system_prompt: String,
    /// Effective UI/prompt language: en | fr | es.
    #[serde(default = "crate::prompt::default_language")]
    pub language: String,
    /// Per-language prompt templates. Empty in Default so old settings files
    /// can be migrated without losing the existing custom prompt.
    #[serde(default)]
    pub system_prompts: BTreeMap<String, String>,
    pub embedder: EmbedderKind,
    pub tenant_name: String,
    pub active_session_id: Option<SessionId>,
    pub onboarding_complete: bool,
    pub show_reasoning: bool,
    pub streaming: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            base_url: "http://localhost:11434/v1".to_string(),
            model: "beam:cloud".to_string(),
            context_window: 1_048_576,
            compact_at_ratio: 0.50,
            compact_to_ratio: 0.25,
            max_tokens: 4096,
            temperature: None,
            reasoning_effort: Some("low".to_string()),
            timeout_secs: 300,
            tokenizer: "auto".to_string(),
            bot_name: crate::prompt::DEFAULT_BOT_NAME.to_string(),
            system_prompt: crate::prompt::DEFAULT_SYSTEM_PROMPT.to_string(),
            language: crate::prompt::default_language(),
            system_prompts: BTreeMap::new(),
            embedder: EmbedderKind::Fast,
            tenant_name: "local".to_string(),
            active_session_id: None,
            onboarding_complete: false,
            show_reasoning: true,
            streaming: true,
        }
    }
}

impl Settings {
    /// Normalizes user-editable identity fields (old files, direct construction,
    /// and API patches all pass through here). The per-language map is the
    /// source of truth; `system_prompt` is the active language's entry.
    pub fn normalize(&mut self) {
        self.bot_name = crate::prompt::sanitize_bot_name(&self.bot_name);
        let language = crate::prompt::normalize_language(&self.language).to_string();
        let had_map = !self.system_prompts.is_empty();
        let previous_prompt = self.system_prompt.clone();
        self.language = language.clone();

        // Old settings had one prompt and no map: preserve it as the active
        // language's prompt before filling the other languages with defaults.
        if !had_map && !previous_prompt.trim().is_empty() {
            self.system_prompts.insert(
                language.clone(),
                crate::prompt::sanitize_system_prompt_for(&previous_prompt, &language),
            );
        }
        for code in crate::prompt::SUPPORTED_LANGUAGES {
            if !self.system_prompts.contains_key(code) {
                self.system_prompts.insert(
                    code.to_string(),
                    crate::prompt::default_system_prompt(code).to_string(),
                );
            }
            let cleaned = crate::prompt::sanitize_system_prompt_for(
                self.system_prompts
                    .get(code)
                    .map(String::as_str)
                    .unwrap_or(""),
                code,
            );
            self.system_prompts.insert(code.to_string(), cleaned);
        }
        self.system_prompt = self
            .system_prompts
            .get(&language)
            .cloned()
            .unwrap_or_else(|| crate::prompt::default_system_prompt(&language).to_string());
    }

    pub fn load(path: &Path) -> Self {
        let mut settings = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Settings>(&text).ok())
            .unwrap_or_default();
        settings.normalize();
        settings
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, serde_json::to_vec_pretty(self)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(temp, path)?;
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SettingsPatch {
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub context_window: Option<usize>,
    pub compact_at_ratio: Option<f32>,
    pub compact_to_ratio: Option<f32>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub clear_temperature: Option<bool>,
    pub reasoning_effort: Option<String>,
    pub clear_reasoning_effort: Option<bool>,
    pub timeout_secs: Option<u64>,
    pub tokenizer: Option<String>,
    pub bot_name: Option<String>,
    pub system_prompt: Option<String>,
    pub language: Option<String>,
    pub embedder: Option<EmbedderKind>,
    pub tenant_name: Option<String>,
    pub onboarding_complete: Option<bool>,
    pub show_reasoning: Option<bool>,
    pub streaming: Option<bool>,
    /// Write-only: stored in Engine memory and forwarded to the LLM client.
    pub api_key: Option<String>,
    pub clear_api_key: Option<bool>,
}

impl SettingsPatch {
    pub fn apply(&self, settings: &mut Settings) {
        // Seed/migrate the per-language map before a language change so the
        // old prompt is preserved under its own language, not the new one.
        if settings.system_prompts.is_empty() {
            settings.normalize();
        }
        if let Some(value) = &self.base_url {
            settings.base_url = value.clone();
        }
        if let Some(value) = &self.model {
            settings.model = value.clone();
        }
        if let Some(value) = self.context_window {
            settings.context_window = value;
        }
        if let Some(value) = self.compact_at_ratio {
            settings.compact_at_ratio = value.clamp(0.05, 0.95);
        }
        if let Some(value) = self.compact_to_ratio {
            settings.compact_to_ratio = value.clamp(0.05, 0.95);
        }
        if let Some(value) = self.max_tokens {
            settings.max_tokens = value;
        }
        if self.clear_temperature == Some(true) {
            settings.temperature = None;
        } else if let Some(value) = self.temperature {
            settings.temperature = Some(value);
        }
        if self.clear_reasoning_effort == Some(true) {
            settings.reasoning_effort = None;
        } else if let Some(value) = &self.reasoning_effort {
            settings.reasoning_effort = if value.is_empty() {
                None
            } else {
                Some(value.clone())
            };
        }
        if let Some(value) = self.timeout_secs {
            settings.timeout_secs = value.max(1);
        }
        if let Some(value) = &self.tokenizer {
            settings.tokenizer = value.clone();
        }
        if let Some(value) = &self.bot_name {
            settings.bot_name = crate::prompt::sanitize_bot_name(value);
        }
        if let Some(value) = &self.language {
            settings.language = crate::prompt::normalize_language(value).to_string();
        }
        if let Some(value) = &self.system_prompt {
            let language = crate::prompt::normalize_language(&settings.language).to_string();
            settings.system_prompts.insert(
                language.clone(),
                crate::prompt::sanitize_system_prompt_for(value, &language),
            );
        }
        if let Some(value) = self.embedder {
            settings.embedder = value;
        }
        if let Some(value) = &self.tenant_name {
            settings.tenant_name = value.clone();
        }
        if let Some(value) = self.onboarding_complete {
            settings.onboarding_complete = value;
        }
        if let Some(value) = self.show_reasoning {
            settings.show_reasoning = value;
        }
        if let Some(value) = self.streaming {
            settings.streaming = value;
        }
        settings.schema_version = SETTINGS_SCHEMA_VERSION;
        settings.normalize();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResolvedPaths {
    pub rustybot_dir: PathBuf,
    pub data_dir: PathBuf,
    pub weights_dir: PathBuf,
    pub tokenizers_dir: PathBuf,
    pub run_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub settings_path: PathBuf,
    pub socket_path: PathBuf,
}

impl ResolvedPaths {
    pub fn resolve() -> Self {
        Self {
            rustybot_dir: paths::rustybot_dir(),
            data_dir: paths::data_dir(),
            weights_dir: paths::weights_dir(),
            tokenizers_dir: paths::tokenizers_dir(),
            run_dir: paths::run_dir(),
            logs_dir: paths::logs_dir(),
            settings_path: paths::settings_path(),
            socket_path: paths::socket_path(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DegradedReason {
    TokenizerFallback { requested: String, used: String },
    ApproximateTokenizer { model: String, used: String },
    EmbedderFallback { reason: String },
    MissingTokenizer { name: String, path: PathBuf },
    MissingWeights { path: PathBuf },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SettingsSnapshot {
    pub settings: Settings,
    pub api_key_set: bool,
    pub resolved: ResolvedPaths,
    pub tokenizer_name: String,
    pub model_context_window: usize,
    pub degraded: Vec<DegradedReason>,
    /// Canonical defaults, so the app can reset without duplicating the text.
    pub default_bot_name: String,
    pub default_system_prompt: String,
    pub max_bot_name_chars: usize,
    pub max_system_prompt_chars: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_get_identity_defaults() {
        let settings: Settings = serde_json::from_str(r#"{"model":"beam:cloud"}"#).unwrap();
        assert_eq!(settings.bot_name, crate::prompt::DEFAULT_BOT_NAME);
        assert_eq!(settings.system_prompt, crate::prompt::DEFAULT_SYSTEM_PROMPT);
        assert_eq!(settings.language, "en");
        assert!(settings.system_prompts.is_empty());
    }

    #[test]
    fn old_custom_prompt_migrates_into_its_language() {
        let mut settings: Settings = serde_json::from_str(
            r#"{"model":"beam:cloud","system_prompt":"A custom English prompt."}"#,
        )
        .unwrap();
        settings.normalize();
        assert_eq!(settings.language, "en");
        assert_eq!(settings.system_prompts["en"], "A custom English prompt.");
        assert_eq!(settings.system_prompt, "A custom English prompt.");
        assert_eq!(
            settings.system_prompts["fr"],
            crate::prompt::DEFAULT_SYSTEM_PROMPT_FR
        );
        assert_eq!(
            settings.system_prompts["es"],
            crate::prompt::DEFAULT_SYSTEM_PROMPT_ES
        );
    }

    #[test]
    fn language_switch_and_per_language_prompts() {
        let mut settings = Settings::default();
        settings.normalize();
        assert_eq!(settings.system_prompt, crate::prompt::DEFAULT_SYSTEM_PROMPT);

        SettingsPatch {
            language: Some("fr".to_string()),
            ..Default::default()
        }
        .apply(&mut settings);
        assert_eq!(settings.language, "fr");
        assert_eq!(
            settings.system_prompt,
            crate::prompt::DEFAULT_SYSTEM_PROMPT_FR
        );

        SettingsPatch {
            system_prompt: Some("Prompt français personnalisé.".to_string()),
            ..Default::default()
        }
        .apply(&mut settings);
        assert_eq!(settings.system_prompt, "Prompt français personnalisé.");

        SettingsPatch {
            language: Some("en".to_string()),
            ..Default::default()
        }
        .apply(&mut settings);
        assert_eq!(settings.system_prompt, crate::prompt::DEFAULT_SYSTEM_PROMPT);

        SettingsPatch {
            language: Some("fr".to_string()),
            ..Default::default()
        }
        .apply(&mut settings);
        assert_eq!(settings.system_prompt, "Prompt français personnalisé.");
    }

    #[test]
    fn patch_normalizes_identity() {
        let mut settings = Settings::default();
        SettingsPatch {
            bot_name: Some("  Ada \n Lovelace ".to_string()),
            system_prompt: Some(String::new()),
            ..Default::default()
        }
        .apply(&mut settings);
        assert_eq!(settings.bot_name, "Ada Lovelace");
        assert_eq!(settings.system_prompt, crate::prompt::DEFAULT_SYSTEM_PROMPT);
    }

    #[test]
    fn normalize_is_idempotent() {
        let mut settings = Settings {
            bot_name: "  Ada  ".to_string(),
            system_prompt: "a\r\nb".to_string(),
            ..Default::default()
        };
        settings.normalize();
        let once = settings.clone();
        settings.normalize();
        assert_eq!(once.bot_name, settings.bot_name);
        assert_eq!(once.system_prompt, settings.system_prompt);
        assert_eq!(settings.system_prompt, "a\nb");
    }
}
