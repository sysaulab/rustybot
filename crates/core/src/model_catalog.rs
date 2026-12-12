//! Model catalog: merges the provider's `/v1/models` IDs with optional Ollama
//! `/api/tags` metadata into the list the Settings panel shows.
//!
//! The catalog is always server-reported. Heuristics only fill gaps (context
//! window, tokenizer family) when the server does not supply metadata.

use crate::llm::ModelMetadata;
use crate::model_tokenizers::{default_context_window, detect_from_model};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelCapabilities {
    pub completion: bool,
    pub tools: bool,
    pub thinking: bool,
    pub vision: bool,
    pub audio: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelSource {
    Current,
    Provider,
    Ollama,
    Merged,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub family: String,
    pub tokenizer: String,
    pub context_window: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantization: Option<String>,
    pub capabilities: ModelCapabilities,
    /// True only when the server actually reported a capability list.
    pub capabilities_known: bool,
    pub source: ModelSource,
    pub is_current: bool,
}

/// Builds a deterministic catalog: current model first, then the remaining
/// models by ID. `/v1/models` order is not preserved because families read
/// better sorted once the current model is pinned.
pub fn build_catalog(
    current_model: &str,
    current_context_window: usize,
    provider_models: &[String],
    metadata: &[ModelMetadata],
) -> Vec<ModelInfo> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    for id in std::iter::once(current_model)
        .chain(provider_models.iter().map(String::as_str))
        .chain(metadata.iter().map(|meta| meta.id.as_str()))
    {
        let id = id.trim();
        if id.is_empty() {
            continue;
        }
        if seen.insert(id.to_string()) {
            ids.push(id.to_string());
        }
    }

    let mut catalog: Vec<ModelInfo> = ids
        .into_iter()
        .map(|id| {
            let meta = metadata.iter().find(|meta| meta.id == id);
            let in_provider = provider_models.iter().any(|provider| provider == &id);
            let source = match (in_provider, meta.is_some()) {
                (true, true) => ModelSource::Merged,
                (true, false) => ModelSource::Provider,
                (false, true) => ModelSource::Ollama,
                (false, false) => ModelSource::Current,
            };

            let family = meta
                .and_then(|meta| meta.family.as_deref())
                .map(str::trim)
                .filter(|family| !family.is_empty())
                .map(str::to_string)
                .or_else(|| detect_from_model(&id).map(|asset| asset.family.to_string()))
                .unwrap_or_else(|| "unknown".to_string());

            let tokenizer = detect_from_model(&id)
                .map(|asset| asset.name.to_string())
                .unwrap_or_else(|| "tiktoken:o200k".to_string());

            let context_window = if id == current_model && current_context_window > 0 {
                current_context_window
            } else {
                meta.and_then(|meta| meta.context_length)
                    .filter(|length| *length > 0)
                    .unwrap_or_else(|| default_context_window(&id))
            };

            let mut capabilities = ModelCapabilities::default();
            let capabilities_known = meta.and_then(|meta| meta.capabilities.as_ref());
            if let Some(reported) = capabilities_known {
                for capability in reported {
                    match capability.to_ascii_lowercase().as_str() {
                        "completion" => capabilities.completion = true,
                        "tools" => capabilities.tools = true,
                        "thinking" => capabilities.thinking = true,
                        "vision" => capabilities.vision = true,
                        "audio" => capabilities.audio = true,
                        other if !other.is_empty() => {
                            capabilities.other.push(other.to_string());
                        }
                        _ => {}
                    }
                }
            }

            ModelInfo {
                id: id.clone(),
                family,
                tokenizer,
                context_window,
                parameter_size: meta
                    .and_then(|meta| meta.parameter_size.clone())
                    .filter(|size| !size.trim().is_empty()),
                quantization: meta
                    .and_then(|meta| meta.quantization.clone())
                    .filter(|quantization| !quantization.trim().is_empty()),
                capabilities,
                capabilities_known: capabilities_known.is_some(),
                source,
                is_current: id == current_model,
            }
        })
        .collect();

    catalog.sort_by(|a, b| {
        b.is_current
            .cmp(&a.is_current)
            .then_with(|| a.id.cmp(&b.id))
    });
    catalog
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(
        id: &str,
        family: Option<&str>,
        context_length: Option<usize>,
        capabilities: Option<Vec<&str>>,
    ) -> ModelMetadata {
        ModelMetadata {
            id: id.to_string(),
            family: family.map(str::to_string),
            context_length,
            parameter_size: Some("1.65T".to_string()),
            quantization: Some("FP8".to_string()),
            capabilities: capabilities.map(|caps| caps.into_iter().map(str::to_string).collect()),
        }
    }

    #[test]
    fn merges_provider_and_ollama_metadata() {
        let provider = vec![
            "beam:cloud".to_string(),
            "deepseek-v4-pro:cloud".to_string(),
        ];
        let metadata = vec![metadata(
            "deepseek-v4-pro:cloud",
            Some("deepseek"),
            Some(1_048_576),
            Some(vec!["completion", "tools", "thinking"]),
        )];
        let catalog = build_catalog("beam:cloud", 1_048_576, &provider, &metadata);
        assert_eq!(catalog.len(), 2);
        assert!(catalog[0].is_current);
        assert_eq!(catalog[0].id, "beam:cloud");
        assert_eq!(catalog[0].source, ModelSource::Provider);
        assert_eq!(catalog[0].tokenizer, "tiktoken:o200k");

        let ds = &catalog[1];
        assert_eq!(ds.id, "deepseek-v4-pro:cloud");
        assert_eq!(ds.source, ModelSource::Merged);
        assert_eq!(ds.family, "deepseek");
        assert_eq!(ds.context_window, 1_048_576);
        assert_eq!(ds.parameter_size.as_deref(), Some("1.65T"));
        assert_eq!(ds.quantization.as_deref(), Some("FP8"));
        assert!(ds.capabilities.tools);
        assert!(ds.capabilities.thinking);
        assert!(ds.capabilities_known);
        assert!(!ds.is_current);
    }

    #[test]
    fn falls_back_to_heuristics() {
        let catalog = build_catalog("mystery:1b", 1_048_576, &[], &[]);
        let current = &catalog[0];
        assert_eq!(current.context_window, 1_048_576);
        assert_eq!(current.tokenizer, "tiktoken:o200k");
        assert_eq!(current.family, "unknown");
        assert_eq!(current.source, ModelSource::Current);
        assert!(!current.capabilities_known);
        assert!(!current.capabilities.tools);
    }

    #[test]
    fn unknown_model_uses_default_window() {
        let provider = vec!["mystery:1b".to_string()];
        let catalog = build_catalog("other", 100, &provider, &[]);
        let entry = catalog.iter().find(|info| info.id == "mystery:1b").unwrap();
        assert_eq!(entry.context_window, default_context_window("mystery:1b"));
        assert_eq!(entry.source, ModelSource::Provider);
    }

    #[test]
    fn current_window_wins_over_metadata() {
        let provider = vec!["beam:cloud".to_string()];
        let metadata = vec![metadata(
            "beam:cloud",
            Some("deepseek"),
            Some(131_072),
            Some(vec!["tools"]),
        )];
        let catalog = build_catalog("beam:cloud", 1_048_576, &provider, &metadata);
        assert_eq!(catalog[0].context_window, 1_048_576);
        assert_eq!(catalog[0].source, ModelSource::Merged);
    }

    #[test]
    fn tag_only_models_are_included() {
        let metadata = vec![metadata(
            "gemma3:4b",
            Some("gemma"),
            Some(131_072),
            Some(vec!["completion", "vision"]),
        )];
        let catalog = build_catalog("beam:cloud", 1_048_576, &[], &metadata);
        assert_eq!(catalog.len(), 2);
        let gemma = catalog.iter().find(|info| info.id == "gemma3:4b").unwrap();
        assert_eq!(gemma.source, ModelSource::Ollama);
        assert_eq!(gemma.tokenizer, "gemma-3");
        assert!(gemma.capabilities.vision);
        assert!(!gemma.capabilities.tools);
    }

    #[test]
    fn empty_capabilities_are_known_empty() {
        let provider = vec!["plain:1b".to_string()];
        let metadata = vec![ModelMetadata {
            id: "plain:1b".to_string(),
            family: None,
            context_length: None,
            parameter_size: None,
            quantization: None,
            capabilities: Some(Vec::new()),
        }];
        let catalog = build_catalog("beam:cloud", 1_048_576, &provider, &metadata);
        let plain = catalog.iter().find(|info| info.id == "plain:1b").unwrap();
        assert!(plain.capabilities_known);
        assert!(!plain.capabilities.completion);
        assert!(!plain.capabilities.tools);
    }
}
