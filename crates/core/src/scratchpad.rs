//! Budgeted, versioned working-memory scratchpad.
//!
//! Every edit renders the section map, counts tokens on the whole document,
//! rejects overflow *before* writing, then commits with compare-and-swap.

use crate::domain::Scratchpad;
use crate::ids::TenantId;
use crate::store::{CasOutcome, MemoryStore, StoreError};
use crate::tokenizer::TokenCounter;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SCRATCHPAD_BUDGET: usize = 1000;
pub const MAX_SECTIONS: usize = 8;
pub const MAX_SECTION_NAME: usize = 24;
pub const MAX_CAS_ATTEMPTS: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum ScratchpadOp {
    Replace { section: String, content: String },
    Append { section: String, content: String },
    ClearSection { section: String },
}

impl ScratchpadOp {
    pub fn name(&self) -> &'static str {
        match self {
            ScratchpadOp::Replace { .. } => "replace",
            ScratchpadOp::Append { .. } => "append",
            ScratchpadOp::ClearSection { .. } => "clear_section",
        }
    }
    pub fn section(&self) -> &str {
        match self {
            ScratchpadOp::Replace { section, .. }
            | ScratchpadOp::Append { section, .. }
            | ScratchpadOp::ClearSection { section } => section,
        }
    }
    pub fn content(&self) -> Option<&str> {
        match self {
            ScratchpadOp::Replace { content, .. } | ScratchpadOp::Append { content, .. } => {
                Some(content)
            }
            ScratchpadOp::ClearSection { .. } => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ScratchpadError {
    #[error("scratchpad budget exceeded")]
    BudgetExceeded {
        budget_tokens: usize,
        current_tokens: usize,
        requested_tokens: usize,
        overflow_by: usize,
        operation: String,
        section: String,
        current_version: u64,
    },
    #[error("scratchpad version conflict")]
    VersionConflict {
        expected_version: u64,
        current_version: u64,
        current_tokens: usize,
        current_scratchpad: String,
    },
    #[error("validation: {0}")]
    Validation(String),
    #[error("CAS contention after {0} attempts")]
    Contention(usize),
    #[error("store: {0}")]
    Store(#[from] StoreError),
}

impl ScratchpadError {
    pub fn code(&self) -> &'static str {
        match self {
            ScratchpadError::BudgetExceeded { .. } => "scratchpad_budget_exceeded",
            ScratchpadError::VersionConflict { .. } => "scratchpad_version_conflict",
            ScratchpadError::Validation(_) => "scratchpad_validation_error",
            ScratchpadError::Contention(_) => "scratchpad_contention",
            ScratchpadError::Store(_) => "store_error",
        }
    }

    /// JSON tool-result body (`ok:false`), recoverable by the model.
    pub fn to_json(&self) -> serde_json::Value {
        let error = match self {
            ScratchpadError::BudgetExceeded {
                budget_tokens,
                current_tokens,
                requested_tokens,
                overflow_by,
                operation,
                section,
                current_version,
            } => serde_json::json!({
                "code": "scratchpad_budget_exceeded",
                "budget_tokens": budget_tokens,
                "current_tokens": current_tokens,
                "requested_tokens": requested_tokens,
                "overflow_by": overflow_by,
                "operation": operation,
                "section": section,
                "current_version": current_version,
                "message": "Edit rejected; no changes were written. Shorten the content or clear another section."
            }),
            ScratchpadError::VersionConflict {
                expected_version,
                current_version,
                current_tokens,
                current_scratchpad,
            } => serde_json::json!({
                "code": "scratchpad_version_conflict",
                "expected_version": expected_version,
                "current_version": current_version,
                "current_tokens": current_tokens,
                "current_scratchpad": current_scratchpad,
                "message": format!("Scratchpad changed. Retry with expected_version={current_version}.")
            }),
            ScratchpadError::Validation(msg) => serde_json::json!({
                "code": "scratchpad_validation_error",
                "message": msg,
            }),
            ScratchpadError::Contention(attempts) => serde_json::json!({
                "code": "scratchpad_contention",
                "attempts": attempts,
                "message": "Concurrent edits; retry the operation."
            }),
            ScratchpadError::Store(e) => serde_json::json!({
                "code": "store_error",
                "message": e.to_string(),
            }),
        };
        serde_json::json!({ "ok": false, "error": error })
    }
}

pub fn valid_section_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_SECTION_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn apply_op(
    sections: &mut BTreeMap<String, String>,
    op: &ScratchpadOp,
) -> Result<(), ScratchpadError> {
    let name = op.section();
    if !valid_section_name(name) {
        return Err(ScratchpadError::Validation(format!(
            "section must match [a-z0-9_]{{1,{MAX_SECTION_NAME}}}, got {name:?}"
        )));
    }
    match op {
        ScratchpadOp::Replace { section, content } => {
            if !sections.contains_key(section) && sections.len() >= MAX_SECTIONS {
                return Err(ScratchpadError::Validation(format!(
                    "at most {MAX_SECTIONS} sections"
                )));
            }
            sections.insert(section.clone(), content.clone());
        }
        ScratchpadOp::Append { section, content } => {
            if !sections.contains_key(section) && sections.len() >= MAX_SECTIONS {
                return Err(ScratchpadError::Validation(format!(
                    "at most {MAX_SECTIONS} sections"
                )));
            }
            sections
                .entry(section.clone())
                .or_default()
                .push_str(content);
        }
        ScratchpadOp::ClearSection { section } => {
            sections.remove(section);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn edit(
    store: &dyn MemoryStore,
    tenant: TenantId,
    counter: &dyn TokenCounter,
    op: ScratchpadOp,
    expected_version: Option<u64>,
    now_ms: i64,
    budget: usize,
) -> Result<Scratchpad, ScratchpadError> {
    for _ in 0..MAX_CAS_ATTEMPTS {
        let current = store
            .get_scratchpad(tenant)?
            .unwrap_or_else(|| Scratchpad::empty(tenant));

        if let Some(expected) = expected_version {
            if current.version != expected {
                return Err(ScratchpadError::VersionConflict {
                    expected_version: expected,
                    current_version: current.version,
                    current_tokens: current.token_count,
                    current_scratchpad: current.render(),
                });
            }
        }

        let mut next = current.clone();
        apply_op(&mut next.sections, &op)?;
        let rendered = next.render();
        let requested_tokens = counter.count(&rendered);
        if requested_tokens > budget {
            return Err(ScratchpadError::BudgetExceeded {
                budget_tokens: budget,
                current_tokens: current.token_count,
                requested_tokens,
                overflow_by: requested_tokens - budget,
                operation: op.name().to_string(),
                section: op.section().to_string(),
                current_version: current.version,
            });
        }

        next.version = current.version + 1;
        next.token_count = requested_tokens;
        next.updated_at_ms = now_ms;

        match store.cas_scratchpad(tenant, Some(current.version), &next)? {
            CasOutcome::Ok => return Ok(next),
            CasOutcome::Conflict { current_version } => {
                if expected_version.is_some() {
                    return Err(ScratchpadError::VersionConflict {
                        expected_version: expected_version.unwrap_or(current.version),
                        current_version,
                        current_tokens: current.token_count,
                        current_scratchpad: current.render(),
                    });
                }
                // Blind edit: retry against the fresh version.
            }
        }
    }
    Err(ScratchpadError::Contention(MAX_CAS_ATTEMPTS))
}

pub fn read(store: &dyn MemoryStore, tenant: TenantId) -> Result<Scratchpad, ScratchpadError> {
    Ok(store
        .get_scratchpad(tenant)?
        .unwrap_or_else(|| Scratchpad::empty(tenant)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemStore;
    use crate::tokenizer::CharEstimator;

    fn fixture() -> (MemStore, TenantId) {
        (MemStore::new(), TenantId::fixed(9))
    }

    #[test]
    fn replace_creates_and_versions() {
        let (store, t) = fixture();
        let sp = edit(
            &store,
            t,
            &CharEstimator,
            ScratchpadOp::Replace {
                section: "plan".into(),
                content: "find kyoto memories".into(),
            },
            Some(0),
            1,
            SCRATCHPAD_BUDGET,
        )
        .unwrap();
        assert_eq!(sp.version, 1);
        assert!(sp.token_count > 0);
        assert!(sp.render().contains("## plan"));
    }

    #[test]
    fn overflow_is_rejected_without_write() {
        let (store, t) = fixture();
        let big = "word ".repeat(200); // ~250 tokens by chars/4
        let err = edit(
            &store,
            t,
            &CharEstimator,
            ScratchpadOp::Append {
                section: "notes".into(),
                content: big,
            },
            None,
            1,
            50,
        )
        .unwrap_err();
        match err {
            ScratchpadError::BudgetExceeded {
                budget_tokens,
                current_tokens,
                requested_tokens,
                overflow_by,
                current_version,
                ..
            } => {
                assert_eq!(budget_tokens, 50);
                assert_eq!(current_tokens, 0);
                assert!(requested_tokens > 50);
                assert_eq!(overflow_by, requested_tokens - 50);
                assert_eq!(current_version, 0);
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(store.get_scratchpad(t).unwrap().is_none());
    }

    #[test]
    fn stale_version_conflicts() {
        let (store, t) = fixture();
        edit(
            &store,
            t,
            &CharEstimator,
            ScratchpadOp::Replace {
                section: "a".into(),
                content: "x".into(),
            },
            None,
            1,
            1000,
        )
        .unwrap();
        let err = edit(
            &store,
            t,
            &CharEstimator,
            ScratchpadOp::Append {
                section: "a".into(),
                content: "y".into(),
            },
            Some(0),
            2,
            1000,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            ScratchpadError::VersionConflict {
                expected_version: 0,
                current_version: 1,
                ..
            }
        ));
    }

    #[test]
    fn clear_section_removes_it() {
        let (store, t) = fixture();
        edit(
            &store,
            t,
            &CharEstimator,
            ScratchpadOp::Replace {
                section: "notes".into(),
                content: "hello".into(),
            },
            None,
            1,
            1000,
        )
        .unwrap();
        let sp = edit(
            &store,
            t,
            &CharEstimator,
            ScratchpadOp::ClearSection {
                section: "notes".into(),
            },
            None,
            2,
            1000,
        )
        .unwrap();
        assert_eq!(sp.version, 2);
        assert!(sp.sections.is_empty());
        assert_eq!(sp.token_count, 0);
    }

    #[test]
    fn invalid_section_name_rejected() {
        let (store, t) = fixture();
        let err = edit(
            &store,
            t,
            &CharEstimator,
            ScratchpadOp::Replace {
                section: "Bad Name".into(),
                content: "x".into(),
            },
            None,
            1,
            1000,
        )
        .unwrap_err();
        assert!(matches!(err, ScratchpadError::Validation(_)));
    }
}
