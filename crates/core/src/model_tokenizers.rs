//! Registry for exact generation-model tokenizers.
//!
//! The tokenizer files are multi-MB assets and are gitignored; run
//! `spike download-tokenizers` (or set `RUSTYBOT_TOKENIZER_DIR`) to populate
//! them. The registry keeps the download reproducible and maps model families
//! to files.

use crate::tokenizer::{CharEstimator, HfTokenizerCounter, TiktokenCounter, TokenCounter};
use anyhow::{Context, Result, anyhow, bail};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub struct TokenizerAsset {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub family: &'static str,
    pub filename: &'static str,
    pub url: &'static str,
}

pub const ASSETS: &[TokenizerAsset] = &[
    TokenizerAsset {
        name: "deepseek-v3",
        aliases: &[
            "deepseek",
            "deepseek-v3",
            "deepseek-v3.1",
            "deepseek-v3.2",
            "deepseek-r1",
        ],
        family: "deepseek",
        filename: "deepseek-v3.json",
        url: "https://huggingface.co/deepseek-ai/DeepSeek-V3/resolve/main/tokenizer.json",
    },
    TokenizerAsset {
        name: "deepseek-v2",
        aliases: &["deepseek-v2", "deepseek-coder-v2"],
        family: "deepseek",
        filename: "deepseek-v2.json",
        url: "https://huggingface.co/deepseek-ai/DeepSeek-V2/resolve/main/tokenizer.json",
    },
    TokenizerAsset {
        name: "gemma-2",
        aliases: &["gemma", "gemma-2", "gemma2"],
        family: "gemma",
        filename: "gemma-2.json",
        url: "https://huggingface.co/unsloth/gemma-2-2b/resolve/main/tokenizer.json",
    },
    TokenizerAsset {
        name: "gemma-3",
        aliases: &["gemma-3", "gemma3"],
        family: "gemma",
        filename: "gemma-3.json",
        url: "https://huggingface.co/unsloth/gemma-3-1b-it/resolve/main/tokenizer.json",
    },
    TokenizerAsset {
        name: "qwen2.5",
        aliases: &["qwen", "qwen2", "qwen2.5", "qwen3"],
        family: "qwen",
        filename: "qwen2.5.json",
        url: "https://huggingface.co/Qwen/Qwen2.5-7B-Instruct/resolve/main/tokenizer.json",
    },
    TokenizerAsset {
        name: "mistral-v0.3",
        aliases: &["mistral", "mistral-v0.3"],
        family: "mistral",
        filename: "mistral-v0.3.json",
        url: "https://huggingface.co/mistralai/Mistral-7B-Instruct-v0.3/resolve/main/tokenizer.json",
    },
    TokenizerAsset {
        name: "llama-3.2",
        aliases: &["llama", "llama-3.2", "llama3"],
        family: "llama",
        filename: "llama-3.2.json",
        url: "https://huggingface.co/unsloth/Llama-3.2-3B-Instruct/resolve/main/tokenizer.json",
    },
];

/// `RUSTYBOT_TOKENIZER_DIR` wins; otherwise `~/.rustybot/tokenizers`, with a
/// legacy fallback to the spike's own `tokenizers/` directory.
pub fn default_dir() -> PathBuf {
    let dir = crate::paths::tokenizers_dir();
    if dir.exists() {
        return dir;
    }
    let legacy = PathBuf::from("spike/tokenizers");
    if legacy.exists() {
        return legacy;
    }
    dir
}

/// Best-known context window for the model family. The chat lets
/// `--context-window` override this; local model metadata is authoritative.
pub fn default_context_window(model: &str) -> usize {
    let model = model.to_ascii_lowercase();
    if model.contains("beam") || model.contains("deepseek-v4") {
        1_048_576
    } else if model.contains("gemma-4") || model.contains("gemma4") {
        262_144
    } else if model.contains("gemma-3")
        || model.contains("gemma3")
        || model.contains("qwen")
        || model.contains("deepseek")
        || model.contains("llama")
    {
        131_072
    } else if model.contains("mistral") {
        32_768
    } else if model.contains("gemma") {
        8_192
    } else {
        8_192
    }
}

pub fn find_asset(spec: &str) -> Option<&'static TokenizerAsset> {
    let spec = spec.to_ascii_lowercase();
    ASSETS.iter().find(|asset| {
        asset.name == spec
            || asset
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(&spec))
    })
}

/// Best-effort family detection from an OpenAI-compatible model name.
pub fn detect_from_model(model: &str) -> Option<&'static TokenizerAsset> {
    let model = model.to_ascii_lowercase();
    if model.contains("deepseek-v2") || model.contains("deepseek-coder-v2") {
        return find_asset("deepseek-v2");
    }
    if model.contains("deepseek") {
        return find_asset("deepseek-v3");
    }
    if model.contains("gemma-4") || model.contains("gemma4") {
        // No Gemma 4 tokenizer asset yet; Gemma 3 is the closest generation.
        return find_asset("gemma-3");
    }
    if model.contains("gemma-3") || model.contains("gemma3") {
        return find_asset("gemma-3");
    }
    if model.contains("gemma") {
        return find_asset("gemma-2");
    }
    if model.contains("qwen") {
        return find_asset("qwen2.5");
    }
    if model.contains("mistral") {
        return find_asset("mistral-v0.3");
    }
    if model.contains("llama") {
        return find_asset("llama-3.2");
    }
    None
}

pub fn resolve(spec: &str, model: Option<&str>, dir: &Path) -> Result<PathBuf> {
    let spec = spec.trim();
    if spec.ends_with(".json") || spec.contains('/') || spec.contains('\\') {
        let path = PathBuf::from(spec);
        if path.exists() {
            return Ok(path);
        }
        bail!("tokenizer file not found: {}", path.display());
    }
    let asset = if spec.eq_ignore_ascii_case("auto") || spec.eq_ignore_ascii_case("from-model") {
        detect_from_model(model.unwrap_or("")).ok_or_else(|| {
            anyhow!(
                "--tokenizer auto could not detect a family from model {:?}; pass --tokenizer deepseek|gemma|qwen|mistral|llama|char or a path",
                model.unwrap_or("")
            )
        })?
    } else {
        find_asset(spec).ok_or_else(|| {
            anyhow!(
                "unknown tokenizer `{spec}`; known: {}",
                ASSETS.iter().map(|a| a.name).collect::<Vec<_>>().join(", ")
            )
        })?
    };
    Ok(dir.join(asset.filename))
}

pub fn load(spec: &str, model: Option<&str>, dir: &Path) -> Result<Arc<dyn TokenCounter>> {
    match spec.trim().to_ascii_lowercase().as_str() {
        "char" | "chars/4" => return Ok(Arc::new(CharEstimator)),
        "tiktoken" | "tiktoken:cl100k" => {
            return Ok(Arc::new(
                TiktokenCounter::cl100k().context("load tiktoken cl100k")?,
            ));
        }
        "tiktoken:o200k" => {
            return Ok(Arc::new(
                TiktokenCounter::o200k().context("load tiktoken o200k")?,
            ));
        }
        _ => {}
    }

    // `auto` prefers an exact family tokenizer, then falls back to a
    // conservative BPE estimate (o200k) for unknown/cloud models.
    if spec.eq_ignore_ascii_case("auto") || spec.eq_ignore_ascii_case("from-model") {
        if let Some(asset) = detect_from_model(model.unwrap_or("")) {
            let path = dir.join(asset.filename);
            if !path.exists() {
                bail!(
                    "tokenizer `{}` is missing at {}. Run `spike download-tokenizers` or set RUSTYBOT_TOKENIZER_DIR.",
                    asset.name,
                    path.display()
                );
            }
            return Ok(Arc::new(HfTokenizerCounter::from_file(&path)?));
        }
        eprintln!(
            "[tokenizer] no exact tokenizer for model {:?}; falling back to tiktoken o200k",
            model.unwrap_or("")
        );
        return Ok(Arc::new(
            TiktokenCounter::o200k().context("load tiktoken o200k")?,
        ));
    }

    let path = resolve(spec, model, dir)?;
    if !path.exists() {
        bail!(
            "tokenizer `{spec}` is missing at {}. Run `spike download-tokenizers` or set RUSTYBOT_TOKENIZER_DIR.",
            path.display()
        );
    }
    Ok(Arc::new(HfTokenizerCounter::from_file(&path)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_families() {
        assert_eq!(
            detect_from_model("deepseek-r1:8b").map(|a| a.name),
            Some("deepseek-v3")
        );
        assert_eq!(
            detect_from_model("deepseek-coder-v2").map(|a| a.name),
            Some("deepseek-v2")
        );
        assert_eq!(
            detect_from_model("gemma3:4b").map(|a| a.name),
            Some("gemma-3")
        );
        assert_eq!(
            detect_from_model("gemma4:cloud").map(|a| a.name),
            Some("gemma-3")
        );
        assert_eq!(
            detect_from_model("gemma-2-9b").map(|a| a.name),
            Some("gemma-2")
        );
        assert_eq!(
            detect_from_model("qwen2.5:7b").map(|a| a.name),
            Some("qwen2.5")
        );
        assert_eq!(
            detect_from_model("mistral:7b").map(|a| a.name),
            Some("mistral-v0.3")
        );
        assert_eq!(
            detect_from_model("llama3.2:3b").map(|a| a.name),
            Some("llama-3.2")
        );
        assert!(detect_from_model("mock").is_none());
    }

    #[test]
    fn context_windows() {
        assert_eq!(default_context_window("beam:cloud"), 1_048_576);
        assert_eq!(default_context_window("deepseek-v4-pro:cloud"), 1_048_576);
        assert_eq!(default_context_window("gemma3:4b"), 131_072);
        assert_eq!(default_context_window("gemma4:cloud"), 262_144);
        assert_eq!(default_context_window("qwen2.5:7b"), 131_072);
        assert_eq!(default_context_window("mistral:7b"), 32_768);
        assert_eq!(default_context_window("mystery:1b"), 8_192);
    }

    #[test]
    fn registry_files_load_if_present() {
        let dir = default_dir();
        for asset in ASSETS {
            let path = dir.join(asset.filename);
            if !path.exists() {
                eprintln!("[tokenizer test] skip missing {}", path.display());
                continue;
            }
            let counter = HfTokenizerCounter::from_file(&path)
                .unwrap_or_else(|e| panic!("load {}: {e}", path.display()));
            assert!(
                counter.count("hello world") > 0,
                "{} counted zero tokens",
                asset.name
            );
            eprintln!(
                "[tokenizer test] {} ({}): {} tokens for 'hello world'",
                asset.name,
                asset.family,
                counter.count("hello world")
            );
        }
    }
}
