//! Neutral history model: files → changes, each change stored once with the
//! refs that contain its commit, raw author/committer identities and the
//! repository's `.mailmap` text (D17, D19).
//!
//! The metric never reads Gitana's format; `legacy` converts it into this
//! model. `busfactor-rs-git` reports what git says as a [`RawHistory`], and
//! `legacy::resolve` turns that into a `History` by Gitana's rules.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// Index into [`History::refs`].
pub type RefId = u32;
/// Index into [`History::commits`].
pub type CommitId = u32;

/// A person as git records them, before any alias matching or `.mailmap`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Identity {
    pub name: String,
    pub email: String,
}

/// One commit, stored once however many files and refs it touches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub sha: String,
    pub author: Identity,
    pub committer: Identity,
    /// `YYYY-MM-DD HH:MM:SS`, as Gitana exports it.
    pub authored_date: String,
    /// `YYYY-MM-DD HH:MM:SS`, as Gitana exports it.
    pub committed_date: String,
}

/// One change of a file: the commit, and every ref that contains it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub commit: CommitId,
    pub refs: Vec<RefId>,
}

/// A file and its changes, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// Path relative to the repository root, `/`-separated.
    pub path: String,
    /// Newest first. Order among changes with the same date is kept as given.
    pub changes: Vec<Change>,
}

/// The input of every metric computation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    /// Project name shown in reports.
    pub project: String,
    /// The ref this history was taken for.
    pub reference: RefId,
    pub refs: Vec<String>,
    /// In the order the source met them; for git, oldest first. Identity
    /// rules that keep the first name seen depend on this order.
    pub commits: Vec<Commit>,
    pub files: Vec<File>,
    /// The repository's `.mailmap` text, if it has one (D19).
    pub mailmap: Option<String>,
}

impl History {
    pub fn commit(&self, id: CommitId) -> &Commit {
        &self.commits[id as usize]
    }

    pub fn ref_name(&self, id: RefId) -> &str {
        &self.refs[id as usize]
    }
}

/// What git reports, before any mode's rules: per commit its refs and the
/// paths it changed. `legacy::resolve` turns it into a [`History`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawHistory {
    /// The repository's own name, e.g. its directory.
    pub project: String,
    /// The ref to analyze.
    pub reference: RefId,
    pub refs: Vec<String>,
    /// Oldest first.
    pub commits: Vec<RawCommit>,
    pub mailmap: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawCommit {
    pub commit: Commit,
    /// Every ref whose history contains the commit.
    pub refs: Vec<RefId>,
    /// A commit without parents, whose changes add its whole tree.
    pub root: bool,
    /// At the boundary of a shallow clone: git shows it as adding its whole
    /// tree, although its parent may be in the repository.
    pub shallow: bool,
    /// Against the only parent, if that is in the repository. Empty for
    /// merges.
    pub changes: Vec<PathChange>,
}

/// One path changed by a commit, with `git diff --numstat` line counts
/// (0 and 0 for binary content).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathChange {
    pub path: String,
    pub kind: ChangeKind,
    pub added: u32,
    pub removed: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    /// Moved from another path, possibly with edits; line counts are those
    /// edits.
    Renamed {
        from: String,
    },
}

impl RawHistory {
    pub fn ref_name(&self, id: RefId) -> &str {
        &self.refs[id as usize]
    }
}

impl File {
    /// The last path segment.
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// Every ancestor directory with a trailing `/`, innermost first; `["/"]`
    /// for a file in the root. Gitana's `FileUtil.get_directories`.
    pub fn dirs(&self) -> Vec<String> {
        let parts: Vec<&str> = self.path.split('/').collect();
        let parents = &parts[..parts.len() - 1];
        if parents.is_empty() {
            return vec!["/".to_owned()];
        }
        (1..=parents.len())
            .rev()
            .map(|n| parents[..n].iter().map(|p| format!("{p}/")).collect())
            .collect()
    }

    /// The extension without dots, or `""`. Python's `os.path.splitext` on the
    /// whole path followed by `strip(".")`, as Gitana stores it: leading dots
    /// of the name do not start an extension (`.gitignore` has none).
    pub fn extension(&self) -> &str {
        let name = self.name();
        match name.rfind('.') {
            Some(dot) if name[..dot].bytes().any(|b| b != b'.') => name[dot..].trim_matches('.'),
            _ => "",
        }
    }
}

/// Builds a [`History`], interning refs and commits.
#[derive(Debug)]
pub struct HistoryBuilder {
    project: String,
    reference: RefId,
    refs: IndexMap<String, ()>,
    commits: IndexMap<String, Commit>,
    files: Vec<File>,
    mailmap: Option<String>,
}

/// A commit's sha is already known with different metadata.
#[derive(Debug, thiserror::Error)]
#[error("commit {sha} appears with different author, committer or dates")]
pub struct ConflictingCommit {
    pub sha: String,
}

impl HistoryBuilder {
    pub fn new(project: impl Into<String>, reference: &str) -> Self {
        let mut builder = Self {
            project: project.into(),
            reference: 0,
            refs: IndexMap::new(),
            commits: IndexMap::new(),
            files: Vec::new(),
            mailmap: None,
        };
        builder.reference = builder.ref_id(reference);
        builder
    }

    pub fn ref_id(&mut self, name: &str) -> RefId {
        let index = match self.refs.get_index_of(name) {
            Some(index) => index,
            None => self.refs.insert_full(name.to_owned(), ()).0,
        };
        to_id(index)
    }

    /// Returns the id of `commit`, adding it on first sight.
    pub fn commit_id(&mut self, commit: Commit) -> Result<CommitId, ConflictingCommit> {
        if let Some((index, _, known)) = self.commits.get_full(&commit.sha) {
            return if *known == commit {
                Ok(to_id(index))
            } else {
                Err(ConflictingCommit { sha: commit.sha })
            };
        }
        Ok(to_id(
            self.commits.insert_full(commit.sha.clone(), commit).0,
        ))
    }

    pub fn add_file(&mut self, path: impl Into<String>, changes: Vec<Change>) {
        self.files.push(File {
            path: path.into(),
            changes,
        });
    }

    pub fn mailmap(&mut self, text: Option<String>) {
        self.mailmap = text;
    }

    pub fn build(self) -> History {
        History {
            project: self.project,
            reference: self.reference,
            refs: self.refs.into_keys().collect(),
            commits: self.commits.into_values().collect(),
            files: self.files,
            mailmap: self.mailmap,
        }
    }
}

fn to_id(index: usize) -> u32 {
    u32::try_from(index).expect("more than u32::MAX refs or commits")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> File {
        File {
            path: path.to_owned(),
            changes: Vec::new(),
        }
    }

    #[test]
    fn dirs_follow_gitana() {
        assert_eq!(file("setup.py").dirs(), ["/"]);
        assert_eq!(
            file("doc/en/example/parametrize.rst").dirs(),
            ["doc/en/example/", "doc/en/", "doc/"]
        );
    }

    #[test]
    fn extension_follows_python_splitext() {
        for (path, ext) in [
            ("a/b.py", "py"),
            ("AUTHORS", ""),
            ("a.b/AUTHORS", ""),
            (".gitignore", ""),
            ("x/..hidden", ""),
            ("x/.config.toml", "toml"),
            ("archive.tar.GZ", "GZ"),
            ("trailing.", ""),
            ("double..", ""),
        ] {
            assert_eq!(file(path).extension(), ext, "{path}");
        }
    }

    #[test]
    fn builder_interns_and_rejects_conflicts() {
        let who = Identity {
            name: "a".into(),
            email: "a@x".into(),
        };
        let commit = Commit {
            sha: "1".into(),
            author: who.clone(),
            committer: who,
            authored_date: "2020-01-01 00:00:00".into(),
            committed_date: "2020-01-01 00:00:00".into(),
        };
        let mut b = HistoryBuilder::new("p", "main");
        assert_eq!(b.ref_id("dev"), 1);
        assert_eq!(b.ref_id("main"), 0);
        assert_eq!(b.commit_id(commit.clone()).unwrap(), 0);
        assert_eq!(b.commit_id(commit.clone()).unwrap(), 0);
        let mut other = commit;
        other.committed_date = "2021-01-01 00:00:00".into();
        assert!(b.commit_id(other).is_err());
        let h = b.build();
        assert_eq!(h.refs, ["main", "dev"]);
        assert_eq!(h.ref_name(h.reference), "main");
    }
}
