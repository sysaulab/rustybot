//! Compact ambient context injected with the current turn: the model-managed
//! scratchpad, the newest compaction summary, and the EraSummary anchor index.
//!
//! The full recent conversation is sent as real chat messages by the agent
//! (so the 50%/25% context policy has something to compact); this ambient is
//! the slowly-changing memory scaffolding.

use crate::domain::{MemoryKind, NodeFilter, Provenance, Scratchpad};
use crate::ids::TenantId;
use crate::memory::truncate_chars;
use crate::store::MemoryStore;
use anyhow::Result;

#[derive(Clone, Debug)]
pub struct AmbientConfig {
    pub era_anchor_limit: usize,
    pub content_chars: usize,
    pub summary_chars: usize,
}

impl Default for AmbientConfig {
    fn default() -> Self {
        Self {
            era_anchor_limit: 12,
            content_chars: 80,
            summary_chars: 400,
        }
    }
}

pub fn render(store: &dyn MemoryStore, tenant: TenantId, cfg: &AmbientConfig) -> Result<String> {
    let scratchpad = store
        .get_scratchpad(tenant)?
        .unwrap_or_else(|| Scratchpad::empty(tenant));
    let scratchpad_text = if scratchpad.sections.is_empty() {
        "(empty)".to_string()
    } else {
        scratchpad.render()
    };

    let compaction_filter = NodeFilter {
        kinds: vec![MemoryKind::Episodic],
        provenance: Some(Provenance::Compaction),
        ..Default::default()
    };
    let compactions = store.scan_nodes(tenant, &compaction_filter, 64)?;
    let summary_text = compactions
        .iter()
        .max_by_key(|node| node.created_at_ms)
        .map(|node| truncate_chars(&node.content, cfg.summary_chars))
        .unwrap_or_else(|| "(none)".to_string());

    let filter = NodeFilter {
        kinds: vec![MemoryKind::EraSummary],
        ..Default::default()
    };
    let eras = store.scan_nodes(tenant, &filter, cfg.era_anchor_limit)?;
    let era_text = if eras.is_empty() {
        "(none)".to_string()
    } else {
        eras.iter()
            .map(|era| {
                let span = era
                    .span
                    .map(|span| format!("{}-{}", span.start, span.end))
                    .unwrap_or_else(|| "undated".to_string());
                format!(
                    "- {span}: {}",
                    truncate_chars(&era.content, cfg.content_chars)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    Ok(format!(
        "## Scratchpad\n{scratchpad_text}\n\n## Recent summary\n{summary_text}\n\n## Era anchors\n{era_text}\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{MemoryNode, YearSpan};
    use crate::ids::NodeId;
    use crate::store::MemStore;

    #[test]
    fn ambient_has_memory_sections() {
        let store = MemStore::new();
        let t = TenantId::fixed(1);
        let era = MemoryNode::new(
            t,
            NodeId::fixed(1),
            MemoryKind::EraSummary,
            Provenance::Compaction,
            "university years in kyoto",
            None,
            Some(YearSpan::new(2003, 2008)),
            1,
        );
        store.put_node(&era, Some(&[1.0, 0.0])).unwrap();
        let text = render(&store, t, &AmbientConfig::default()).unwrap();
        assert!(text.contains("## Scratchpad"));
        assert!(text.contains("## Recent summary"));
        assert!(text.contains("## Era anchors"));
        assert!(text.contains("2003-2008"));
    }
}
