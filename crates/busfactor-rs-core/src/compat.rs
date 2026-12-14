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
    /// Gitana looks users up by email, or by name when the email is empty,
    /// in a MySQL table with case-insensitive collation, and keeps the
    /// identity it stored first; commits are visited in the given order,
    /// author before committer.
    pub fn identities<'a>(&self, commits: &'a [Commit]) -> Vec<[&'a Identity; 2]> {
        if !self.first_name_per_email {
            return commits.iter().map(|c| [&c.author, &c.committer]).collect();
        }
        let mut first: HashMap<String, &Identity> = HashMap::new();
        let mut resolve = |who: &'a Identity| -> &'a Identity {
            let key = if who.email.is_empty() {
                format!("name:{}", who.name.to_lowercase())
            } else {
                format!("email:{}", who.email.to_lowercase())
            };
            first.entry(key).or_insert(who)
        };
        commits
            .iter()
            .map(|c| {
                let author = resolve(&c.author);
                [author, resolve(&c.committer)]
            })
            .collect()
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
            [["Ann", "GitHub"], ["Ann", "GitHub"], ["Cy", "Cy"]]
        );
        let raw = Compat {
            first_name_per_email: false,
            ..Compat::LEGACY
        };
        assert_eq!(names(raw)[1], ["ann", "Bob"]);
    }
}
