//! The effect strings `guion inspect` reports, and which instruction has which. The table is the
//! VM's own (`guion_vm_core::labels`), so the inspector, the data-terms surface, the flow analysis
//! and a run under terms cannot disagree about a kind. The `terms` package keeps the same list; a
//! test compares them.

pub use guion_vm_core::labels::op_effects;
#[cfg(test)]
pub use guion_vm_core::labels::EFFECT_KINDS;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every quoted `area.name` string in the table is one of [`EFFECT_KINDS`], so a
    /// new effect cannot be reported without being listed (and the list is what the terms
    /// package is compared with).
    #[test]
    fn every_effect_string_in_the_table_is_listed() {
        let source = include_str!("../../vm-core/src/labels.rs");
        let table = &source[source.find("pub fn op_effects").unwrap()..];
        let table = &table[..table.find("\n}\n").unwrap()];
        let mut found = std::collections::BTreeSet::new();
        for piece in table.split('"').skip(1).step_by(2) {
            if piece.contains('.') && piece.chars().all(|c| c.is_ascii_lowercase() || c == '.') {
                found.insert(piece);
            }
        }
        assert!(!found.is_empty());
        for kind in &found {
            assert!(
                EFFECT_KINDS.contains(kind),
                "`{kind}` is reported but not in EFFECT_KINDS"
            );
        }
        let mut sorted = EFFECT_KINDS.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, EFFECT_KINDS, "EFFECT_KINDS is kept sorted");
        assert_eq!(
            found.len(),
            EFFECT_KINDS.len(),
            "EFFECT_KINDS lists a kind no instruction has"
        );
    }
}
