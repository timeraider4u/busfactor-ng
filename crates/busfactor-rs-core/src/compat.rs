//! Compat flags, one per legacy quirk that changes a produced number (D17).
//!
//! `--mode` picks a whole set (D18); tests and the old-versus-new evaluation
//! flip single flags in code. Fixed mode (`Compat::fixed`) arrives in M5.

use std::collections::HashMap;

use crate::history::{Change, Commit, Identity};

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
    /// Gitana's identity matching (D19): one person per email, compared
    /// case-insensitively, named as first seen. Without it identities count
    /// as recorded (`.mailmap` arrives with fixed mode).
    pub first_name_per_email: bool,
}

impl Compat {
    /// The old tool's behaviour, the only mode of v1.0 (D4).
    pub const LEGACY: Compat = Compat {
        duplicate_changes_per_ref: true,
        committers_are_users: true,
        exts_lowercase_last_segment: true,
        drop_leading_empty_author: true,
        first_name_per_email: true,
    };

    /// How many times `change` counts in a file's change list.
    pub fn multiplicity(&self, change: &Change) -> usize {
        if self.duplicate_changes_per_ref {
            change.refs.len()
        } else {
            1
        }
    }

    /// The resolved author and committer of every commit, in `commits` order.
    ///
    /// With `first_name_per_email`, [`GitanaUsers`] decides; an identity
    /// Gitana could not store counts as recorded.
    pub fn identities<'a>(&self, commits: &'a [Commit]) -> Vec<[&'a Identity; 2]> {
        if !self.first_name_per_email {
            return commits.iter().map(|c| [&c.author, &c.committer]).collect();
        }
        let mut users = GitanaUsers::default();
        commits
            .iter()
            .map(|c| {
                let author = users.lookup(&c.author).unwrap_or(&c.author);
                [author, users.lookup(&c.committer).unwrap_or(&c.committer)]
            })
            .collect()
    }
}

/// Gitana's user table: `get_user_id` looks a person up by email, or by
/// name when the email is empty, with MySQL's case-insensitive collation,
/// and inserts them when not found.
///
/// Inserting someone without an email stores the row but returns no id (it
/// is read back by the empty email), so that first commit gets a NULL user;
/// later lookups find the row by name.
#[derive(Debug, Default)]
pub struct GitanaUsers<'a> {
    by_email: HashMap<String, &'a Identity>,
    by_name: HashMap<String, &'a Identity>,
}

impl<'a> GitanaUsers<'a> {
    /// The stored identity for `who`, or `None` where Gitana's id is NULL.
    pub fn lookup(&mut self, who: &'a Identity) -> Option<&'a Identity> {
        let name = who.name.to_lowercase();
        if who.email.is_empty() {
            if let Some(&known) = self.by_name.get(&name) {
                return Some(known);
            }
            self.by_name.insert(name, who);
            return None;
        }
        let email = who.email.to_lowercase();
        if let Some(&known) = self.by_email.get(&email) {
            return Some(known);
        }
        self.by_email.insert(email, who);
        self.by_name.entry(name).or_insert(who);
        Some(who)
    }
}

impl Default for Compat {
    fn default() -> Self {
        Self::LEGACY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(author: (&str, &str), committer: (&str, &str)) -> Commit {
        let who = |(name, email): (&str, &str)| Identity {
            name: name.into(),
            email: email.into(),
        };
        Commit {
            sha: String::new(),
            author: who(author),
            committer: who(committer),
            authored_date: String::new(),
            committed_date: String::new(),
        }
    }

    #[test]
    fn gitana_keeps_the_first_name_per_email() {
        let commits = [
            commit(("Ann", "ann@x.org"), ("GitHub", "noreply@github.com")),
            commit(("ann", "ANN@x.org"), ("Bob", "noreply@github.com")),
            commit(("Cy", ""), ("cy", "")),
            commit(("Bob", ""), ("Dee", "dee@x.org")),
        ];
        let names = |compat: Compat| -> Vec<[String; 2]> {
            compat
                .identities(&commits)
                .iter()
                .map(|[a, c]| [a.name.clone(), c.name.clone()])
                .collect()
        };
        assert_eq!(
            names(Compat::LEGACY),
            [
                ["Ann", "GitHub"],
                ["Ann", "GitHub"],
                // Cy's first lookup stores a row but yields no id.
                ["Cy", "Cy"],
                // Bob was never stored (GitHub's email matched), so he has
                // no id either and counts as recorded.
                ["Bob", "Dee"],
            ]
        );
        let raw = Compat {
            first_name_per_email: false,
            ..Compat::LEGACY
        };
        assert_eq!(names(raw)[1], ["ann", "Bob"]);

        let mut users = GitanaUsers::default();
        let cy = &commits[2].author;
        assert!(users.lookup(cy).is_none());
        assert_eq!(users.lookup(&commits[2].committer), Some(cy));
    }
}
