use anyhow::{Context, Result};
use std::sync::Arc;

/// Counts tokens for the hard scratchpad budget and result-cost caps.
pub trait TokenCounter: Send + Sync {
    fn count(&self, text: &str) -> usize;
    fn name(&self) -> &str;
}

/// Chars/4 estimate. Fast and offline; benchmark baseline only.
#[derive(Clone, Copy, Debug, Default)]
pub struct CharEstimator;

impl TokenCounter for CharEstimator {
    fn count(&self, text: &str) -> usize {
        (text.chars().count() + 3) / 4
    }
    fn name(&self) -> &str {
        "chars/4"
    }
}

/// tiktoken BPE fallback.
pub struct TiktokenCounter {
    bpe: tiktoken_rs::CoreBPE,
    name: &'static str,
}

impl TiktokenCounter {
    pub fn cl100k() -> Result<Self> {
        let bpe = tiktoken_rs::cl100k_base().context("load cl100k_base")?;
        Ok(Self {
            bpe,
            name: "tiktoken:cl100k",
        })
    }
    pub fn o200k() -> Result<Self> {
        let bpe = tiktoken_rs::o200k_base().context("load o200k_base")?;
        Ok(Self {
            bpe,
            name: "tiktoken:o200k",
        })
    }
}

impl TokenCounter for TiktokenCounter {
    fn count(&self, text: &str) -> usize {
        self.bpe.count_ordinary(text)
    }
    fn name(&self) -> &str {
        self.name
    }
}

/// Exact tokenizer loaded from a generation model's `tokenizer.json`.
pub struct HfTokenizerCounter {
    tok: tokenizers::Tokenizer,
    name: String,
}

impl HfTokenizerCounter {
    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let path = path.as_ref();
        let tok = tokenizers::Tokenizer::from_file(path)
            .map_err(|e| anyhow::anyhow!("load tokenizer {}: {e}", path.display()))?;
        Ok(Self {
            tok,
            name: format!("hf:{}", path.display()),
        })
    }
}

impl TokenCounter for HfTokenizerCounter {
    fn count(&self, text: &str) -> usize {
        match self.tok.encode(text, false) {
            Ok(enc) => enc.get_ids().len(),
            Err(_) => CharEstimator.count(text),
        }
    }
    fn name(&self) -> &str {
        &self.name
    }
}

/// Default counter: try tiktoken (offline data may be cached), else chars/4.
pub fn default_counter() -> Arc<dyn TokenCounter> {
    match TiktokenCounter::cl100k() {
        Ok(c) => Arc::new(c),
        Err(_) => Arc::new(CharEstimator),
    }
}

pub fn char_counter() -> Arc<dyn TokenCounter> {
    Arc::new(CharEstimator)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_estimator_is_positive() {
        let c = CharEstimator;
        assert!(c.count("hello world") > 0);
        assert_eq!(c.count(""), 0);
    }

    #[test]
    fn tiktoken_or_fallback_runs() {
        let c = default_counter();
        assert!(c.count("hello world") > 0);
    }
}
