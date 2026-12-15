//! Compat flags, one per legacy quirk that changes a produced number (D17).
//!
//! `--mode` picks a whole set (D18); tests and the old-versus-new evaluation
//! flip single flags in code.

use std::borrow::Cow;
use std::collections::HashMap;

use gix_mailmap::Snapshot;

use crate::history::{self, Change, Commit, History, Identity, RawHistory};
use crate::legacy::{self, ExportStop};
use crate::metric::{Params, Strategy, Thresholds};

/// `--mode` (D18): which rules turn git's history into the metric's input,
/// and which compat flags the metric runs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// The old tool's numbers exactly: Gitana's rules, every ref.
    Legacy,
    /// The quirks corrected, only the analyzed ref (see docs/fixed-mode.md).
    Fixed,
}

impl Mode {
    pub const ALL: [Mode; 2] = [Mode::Legacy, Mode::Fixed];

    /// The name `--mode` takes.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Legacy => "legacy",
            Mode::Fixed => "fixed",
        }
    }

    pub fn from_name(name: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.name() == name)
    }

    pub fn compat(self) -> Compat {
        match self {
            Mode::Legacy => Compat::LEGACY,
            Mode::Fixed => Compat::FIXED,
        }
    }

    /// The metric's parameters in this mode.
    pub fn params(self, strategy: Strategy, thresholds: Thresholds) -> Params {
        Params {
            strategy,
            thresholds,
            compat: self.compat(),
        }
    }

    /// The history to compute from, by Gitana's rules or git's, and in
    /// legacy mode where Gitana's export would have stopped.
    pub fn resolve(self, raw: &RawHistory) -> (History, Option<ExportStop>) {
        match self {
            Mode::Legacy => legacy::resolve_with_stop(raw),
            Mode::Fixed => (history::resolve(raw), None),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Compat {
    /// Count each change once per ref that contains its commit, as Gitana's
    /// export joins changes with every branch and tag.
    pub duplicate_changes_per_ref: bool,
    /// Add committers, not only authors, to the user list
    /// (`user_relevance.json` then lists them with knowledge 0).
    pub committers_are_users: bool,
    /// `extension_relevance.json` counts raw extensions, while `exts.json`
    /// groups by the lowercased extension. Without it both lowercase.
    pub raw_extension_relevance: bool,
    /// Distinct and weighted distinct changes start from a previous author
    /// of `""`, so a leading run of changes by an author with an empty name
    /// is dropped.
    pub drop_leading_empty_author: bool,
    /// Gitana's identity matching (D19): one person per email, compared
    /// case-insensitively, named as first seen. Without it the repository's
    /// `.mailmap` applies, and the metric counts one person per name, as
    /// `git shortlog` does.
    pub first_name_per_email: bool,
    /// Round percentages as Python 2.7 did: the exact binary value, so
    /// 5.265 (stored as 5.26499…) gives 5.26. Without it the shortest
    /// decimal that reads back as the value is rounded, half away from
    /// zero: 5.27.
    pub py27_rounding: bool,
}

impl Compat {
    /// The old tool's behaviour, the only mode of v1.0 (D4).
    pub const LEGACY: Compat = Compat {
        duplicate_changes_per_ref: true,
        committers_are_users: true,
        raw_extension_relevance: true,
        drop_leading_empty_author: true,
        first_name_per_email: true,
        py27_rounding: true,
    };

    /// Every legacy quirk corrected: `--mode fixed` (v1.1).
    pub const FIXED: Compat = Compat {
        duplicate_changes_per_ref: false,
        committers_are_users: false,
        raw_extension_relevance: false,
        drop_leading_empty_author: false,
        first_name_per_email: false,
        py27_rounding: false,
    };

    /// How many times `change` counts in a file's change list.
    pub fn multiplicity(&self, change: &Change) -> usize {
        if self.duplicate_changes_per_ref {
            change.refs.len()
        } else {
            1
        }
    }

    /// The resolved author and committer of every commit, in
    /// `history.commits` order.
    ///
    /// With `first_name_per_email`, [`GitanaUsers`] decides; an identity
    /// Gitana could not store counts as recorded. Without it the history's
    /// `.mailmap` decides.
    pub fn identities<'a>(&self, history: &'a History) -> Vec<[Cow<'a, Identity>; 2]> {
        let commits = &history.commits;
        if !self.first_name_per_email {
            let mailmap = Mailmap::new(history.mailmap.as_deref());
            return commits
                .iter()
                .map(|c| [mailmap.resolve(&c.author), mailmap.resolve(&c.committer)])
                .collect();
        }
        let mut users = GitanaUsers::default();
        commits
            .iter()
            .map(|c: &Commit| {
                let author = users.lookup(&c.author).unwrap_or(&c.author);
                let committer = users.lookup(&c.committer).unwrap_or(&c.committer);
                [Cow::Borrowed(author), Cow::Borrowed(committer)]
            })
            .collect()
    }

    /// A percentage rounded to 2 decimals, as `py27_rounding` says.
    pub fn round(&self, x: f64) -> f64 {
        if self.py27_rounding {
            crate::metric::round_py27(x, 2)
        } else {
            crate::metric::round_decimal(x, 2)
        }
    }
}

/// A repository's `.mailmap`, as git applies it: emails and names compare
/// case-insensitively, and an entry naming the commit's name wins over one
/// with only its email.
pub struct Mailmap(Option<Snapshot>);

impl Mailmap {
    pub fn new(text: Option<&str>) -> Self {
        Mailmap(text.map(|t| Snapshot::from_bytes(t.as_bytes())))
    }

    /// `who` with the name and email the mailmap gives, or as recorded.
    pub fn resolve<'a>(&self, who: &'a Identity) -> Cow<'a, Identity> {
        let Some(snapshot) = &self.0 else {
            return Cow::Borrowed(who);
        };
        let signature = gix_actor::SignatureRef {
            name: who.name.as_bytes().into(),
            email: who.email.as_bytes().into(),
            time: "",
        };
        match snapshot.try_resolve_ref(signature) {
            None => Cow::Borrowed(who),
            Some(mapped) => {
                let text = |b: Option<&gix_actor::bstr::BStr>, raw: &str| {
                    b.map_or_else(
                        || raw.to_owned(),
                        |b| String::from_utf8_lossy(b).into_owned(),
                    )
                };
                Cow::Owned(Identity {
                    name: text(mapped.name, &who.name),
                    email: text(mapped.email, &who.email),
                })
            }
        }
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
        let history = History {
            project: String::new(),
            reference: 0,
            refs: vec!["main".into()],
            commits: commits.to_vec(),
            files: Vec::new(),
            mailmap: None,
        };
        let names = |compat: Compat| -> Vec<[String; 2]> {
            compat
                .identities(&history)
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

    #[test]
    fn mailmap_maps_by_email_and_by_name() {
        let who = |name: &str, email: &str| Identity {
            name: name.into(),
            email: email.into(),
        };
        let map = Mailmap::new(Some(
            "# comment\n\
             Ann Lee <ann@x.org>\n\
             Ann Lee <ann@x.org> <ann@old.org>\n\
             Bob <bob@x.org> bobby <BOB@home>\n",
        ));
        let resolved = |name, email| map.resolve(&who(name, email)).into_owned();
        assert_eq!(resolved("ann", "ANN@x.org"), who("Ann Lee", "ann@x.org"));
        assert_eq!(
            resolved("A. Lee", "ann@old.org"),
            who("Ann Lee", "ann@x.org")
        );
        assert_eq!(resolved("Bobby", "bob@home"), who("Bob", "bob@x.org"));
        // The entry names "bobby": another name with that email keeps its
        // name. gix takes the email's case from the mailmap, where git keeps
        // it; fixed mode counts people by name, so that changes nothing.
        assert_eq!(resolved("Robert", "bob@home"), who("Robert", "BOB@home"));
        assert!(matches!(
            Mailmap::new(None).resolve(&who("a", "b")),
            Cow::Borrowed(_)
        ));
    }
}
