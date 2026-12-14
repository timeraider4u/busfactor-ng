//! Compat flags, one per legacy quirk that changes a produced number (D17).
//!
//! `--mode` picks a whole set (D18); tests and the old-versus-new evaluation
//! flip single flags in code. Fixed mode (`Compat::fixed`) arrives in M5.
//! Gitana alias matching versus `.mailmap` (D19) joins in M2.

use crate::history::Change;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Compat {
    /// Count each change once per ref that contains its commit, as Gitana's
    /// export joins changes with every branch and tag.
    pub duplicate_changes_per_ref: bool,
    /// Add committers, not only authors, to the user list
    /// (`user_relevance.json` then lists them with knowledge 0).
    pub committers_are_users: bool,
    /// Group `exts.json` by the lowercased last dot segment of the extension;
    /// `extension_relevance.json` always uses the raw extension.
    pub exts_lowercase_last_segment: bool,
    /// Distinct and weighted distinct changes start from a previous author
    /// of `""`, so a leading run of changes by an author with an empty name
    /// is dropped.
    pub drop_leading_empty_author: bool,
}

impl Compat {
    /// The old tool's behaviour, the only mode of v1.0 (D4).
    pub const LEGACY: Compat = Compat {
        duplicate_changes_per_ref: true,
        committers_are_users: true,
        exts_lowercase_last_segment: true,
        drop_leading_empty_author: true,
    };

    /// How many times `change` counts in a file's change list.
    pub fn multiplicity(&self, change: &Change) -> usize {
        if self.duplicate_changes_per_ref {
            change.refs.len()
        } else {
            1
        }
    }
}

impl Default for Compat {
    fn default() -> Self {
        Self::LEGACY
    }
}
