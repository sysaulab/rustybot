//! Tunable provenance/kind salience model.
//!
//! The key rule: a memory committed by the model *during its reasoning loop*
//! (`Provenance::Reasoning`) outranks a memory auto-extracted from chat
//! (`Provenance::Conversation`) — higher base, longer half-life, higher floor.

use crate::domain::{MemoryKind, MemoryNode, Provenance};

pub const DAY_MS: f64 = 86_400_000.0;

pub fn base_salience(kind: MemoryKind) -> f32 {
    match kind {
        MemoryKind::CoreAnchor => 1.00,
        MemoryKind::Biographical => 0.85,
        MemoryKind::EraSummary => 0.70,
        MemoryKind::Episodic => 0.60,
    }
}

pub fn kind_floor(kind: MemoryKind) -> f32 {
    match kind {
        MemoryKind::CoreAnchor => 0.95,
        MemoryKind::Biographical => 0.75,
        MemoryKind::EraSummary => 0.60,
        MemoryKind::Episodic => 0.05,
    }
}

/// `None` for anchored kinds that never decay.
pub fn kind_half_life_days(kind: MemoryKind) -> Option<f64> {
    match kind {
        MemoryKind::CoreAnchor => None,
        MemoryKind::Biographical => Some(365.0),
        MemoryKind::EraSummary => Some(180.0),
        MemoryKind::Episodic => Some(30.0),
    }
}

pub fn provenance_multiplier(p: Provenance) -> f32 {
    match p {
        Provenance::Reasoning => 1.25,
        Provenance::Promotion => 1.15,
        Provenance::Conversation => 1.00,
        Provenance::Import => 0.95,
        Provenance::Compaction => 0.90,
    }
}

pub fn provenance_half_life_mult(p: Provenance) -> f64 {
    match p {
        Provenance::Reasoning => 2.0,
        Provenance::Promotion => 1.5,
        _ => 1.0,
    }
}

pub fn provenance_floor_bonus(p: Provenance) -> f32 {
    match p {
        Provenance::Reasoning => 0.10,
        Provenance::Promotion => 0.05,
        _ => 0.0,
    }
}

pub fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

pub fn initial_salience(kind: MemoryKind, provenance: Provenance) -> f32 {
    if kind == MemoryKind::CoreAnchor {
        return 1.0;
    }
    clamp01(base_salience(kind) * provenance_multiplier(provenance))
}

pub fn effective_salience(node: &MemoryNode, now_ms: i64) -> f32 {
    if node.kind == MemoryKind::CoreAnchor {
        return 1.0;
    }
    let floor = (kind_floor(node.kind) + provenance_floor_bonus(node.provenance)).min(0.95);
    let Some(base_half) = kind_half_life_days(node.kind) else {
        return 1.0;
    };
    let half = base_half * provenance_half_life_mult(node.provenance);
    let age_days = ((now_ms - node.last_reinforced_at_ms).max(0) as f64) / DAY_MS;
    let decayed = (node.salience_anchor - floor) * 0.5f64.powf(age_days / half) as f32;
    (floor + decayed).clamp(floor, 1.0)
}

pub fn reinforce(node: &mut MemoryNode, now_ms: i64) {
    let eff = effective_salience(node, now_ms);
    node.salience_anchor = (eff + 0.05).min(1.0);
    node.last_reinforced_at_ms = now_ms;
    node.updated_at_ms = now_ms;
    node.access_count += 1;
}

pub fn promote(node: &mut MemoryNode, new_kind: MemoryKind, now_ms: i64) {
    let eff = effective_salience(node, now_ms);
    node.kind = new_kind;
    node.provenance = Provenance::Promotion;
    node.salience_anchor = eff.max(initial_salience(new_kind, Provenance::Promotion));
    node.last_reinforced_at_ms = now_ms;
    node.updated_at_ms = now_ms;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::YearSpan;
    use crate::ids::{NodeId, TenantId};

    fn node(kind: MemoryKind, prov: Provenance) -> MemoryNode {
        let mut n = MemoryNode::new(
            TenantId::fixed(1),
            NodeId::fixed(1),
            kind,
            prov,
            "x",
            None,
            None,
            0,
        );
        n.salience_anchor = initial_salience(kind, prov);
        n
    }

    #[test]
    fn initial_salience_examples() {
        assert!(
            (initial_salience(MemoryKind::Episodic, Provenance::Reasoning) - 0.75).abs() < 1e-6
        );
        assert!(
            (initial_salience(MemoryKind::Episodic, Provenance::Conversation) - 0.60).abs() < 1e-6
        );
        assert!(
            (initial_salience(MemoryKind::Biographical, Provenance::Reasoning) - 1.0).abs() < 1e-6
        );
        assert!(
            (initial_salience(MemoryKind::Biographical, Provenance::Conversation) - 0.85).abs()
                < 1e-6
        );
        assert!(
            (initial_salience(MemoryKind::Biographical, Provenance::Promotion) - 0.9775).abs()
                < 1e-6
        );
        assert!(
            (initial_salience(MemoryKind::CoreAnchor, Provenance::Conversation) - 1.0).abs() < 1e-6
        );
    }

    #[test]
    fn reasoning_outranks_conversation_after_decay() {
        let mut r = node(MemoryKind::Episodic, Provenance::Reasoning);
        let mut c = node(MemoryKind::Episodic, Provenance::Conversation);
        let now = 60 * DAY_MS as i64;
        r.last_reinforced_at_ms = 0;
        c.last_reinforced_at_ms = 0;
        let re = effective_salience(&r, now);
        let ce = effective_salience(&c, now);
        assert!((re - 0.45).abs() < 1e-4, "reasoning={re}");
        assert!((ce - 0.1875).abs() < 1e-4, "conversation={ce}");
        assert!(re > ce);
    }

    #[test]
    fn anchors_never_drop_below_floor() {
        let mut n = node(MemoryKind::CoreAnchor, Provenance::Conversation);
        n.salience_anchor = 0.2; // deliberately below floor
        let now = 10_000 * DAY_MS as i64;
        assert!((effective_salience(&n, now) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn biographical_floor_holds() {
        let mut n = node(MemoryKind::Biographical, Provenance::Conversation);
        n.salience_anchor = 0.85;
        let now = 100_000 * DAY_MS as i64;
        assert!(effective_salience(&n, now) >= 0.75 - 1e-6);
    }

    #[test]
    fn reinforcement_raises_and_clamps() {
        let mut n = node(MemoryKind::Episodic, Provenance::Conversation);
        let before = effective_salience(&n, 0);
        reinforce(&mut n, 0);
        assert!(effective_salience(&n, 0) > before);
        n.salience_anchor = 1.0;
        reinforce(&mut n, 10);
        assert!((n.salience_anchor - 1.0).abs() < 1e-6);
        assert_eq!(n.access_count, 2);
    }

    #[test]
    fn promotion_sets_provenance_and_floor() {
        let mut n = node(MemoryKind::Episodic, Provenance::Conversation);
        promote(&mut n, MemoryKind::Biographical, 0);
        assert_eq!(n.kind, MemoryKind::Biographical);
        assert_eq!(n.provenance, Provenance::Promotion);
        assert!(effective_salience(&n, 0) >= 0.75);
        let _ = YearSpan::new(0, 1);
    }
}
