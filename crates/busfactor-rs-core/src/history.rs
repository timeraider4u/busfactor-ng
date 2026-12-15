//! Neutral history model: files → changes, each change stored once with the
//! refs that contain its commit, raw author/committer identities and the
//! repository's `.mailmap` text (D17, D19).
//!
//! The metric never reads Gitana's format; `legacy` converts it into this
//! model. `busfactor-rs-git` reports what git says as a [`RawHistory`];
//! `legacy::resolve` turns that into a `History` by Gitana's rules, and
//! [`resolve`] by git's (fixed mode).

use std::collections::HashMap;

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
    /// Every path in the tree of the analyzed ref's tip, sorted: what fixed
    /// mode analyzes.
    #[serde(default)]
    pub tip_files: Vec<String>,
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

    /// The history file: this history as JSON, with the format's name and
    /// version. It holds what both modes need, so one file serves both.
    /// The CLI writes it gzip-compressed.
    pub fn to_file_json(&self) -> String {
        serde_json::to_string(&HistoryFile {
            format: FILE_FORMAT.into(),
            version: FILE_VERSION,
            history: self,
        })
        .expect("a history serializes")
    }

    /// Reads a history file written by [`RawHistory::to_file_json`].
    pub fn from_file_json(text: &str) -> Result<RawHistory, FileError> {
        #[derive(Deserialize)]
        struct Header {
            format: Option<String>,
            version: Option<u32>,
        }
        let header: Header = serde_json::from_str(text).map_err(FileError::Json)?;
        match (header.format.as_deref(), header.version) {
            (Some(FILE_FORMAT), Some(FILE_VERSION)) => {}
            (Some(FILE_FORMAT), Some(version)) => return Err(FileError::Version(version)),
            _ => return Err(FileError::NotAHistoryFile),
        }
        let file: HistoryFile<RawHistory> = serde_json::from_str(text).map_err(FileError::Json)?;
        Ok(file.history)
    }
}

/// The `format` field of a history file.
pub const FILE_FORMAT: &str = "busfactor-rs-history";
/// The `version` field of history files this build reads and writes. A
/// change to [`RawHistory`] that older builds cannot read raises it.
pub const FILE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct HistoryFile<H> {
    format: String,
    version: u32,
    history: H,
}

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("not a busfactor-rs history file (no \"format\": \"{FILE_FORMAT}\")")]
    NotAHistoryFile,
    #[error("history file version {0}; this build reads version {FILE_VERSION}")]
    Version(u32),
    #[error(transparent)]
    Json(serde_json::Error),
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

/// The history of the files at the analyzed ref's tip, as git shows it
/// (fixed mode): every file in the tip's tree, each with the commits of
/// the ref that added, changed or renamed it, following renames back like
/// `git log --follow`.
///
/// Commits are walked newest first. A file's history starts at the commit
/// that added its path, or renamed another path to it; from there the old
/// path is followed. A file without a change among the commits (untouched
/// since a shallow boundary) keeps an empty change list. Every change is
/// in the one ref of a fixed-mode history.
///
/// Only commits of the analyzed ref count, so a history read with every
/// ref (as the history file holds it) gives the same result as one read
/// with only that ref.
pub fn resolve(raw: &RawHistory) -> History {
    let mut builder = HistoryBuilder::new(&raw.project, raw.ref_name(raw.reference));
    // Raw commit index → commit id, for commits of the analyzed ref.
    let ids: Vec<Option<CommitId>> = raw
        .commits
        .iter()
        .map(|c| {
            c.refs.contains(&raw.reference).then(|| {
                builder
                    .commit_id(c.commit.clone())
                    .expect("raw commits have unique shas")
            })
        })
        .collect();
    builder.mailmap(raw.mailmap.clone());
    let reference = builder.ref_id(raw.ref_name(raw.reference));

    let mut changes: Vec<Vec<Change>> = vec![Vec::new(); raw.tip_files.len()];
    // Path → the tip file whose history it holds at this point of the walk.
    let mut tracked: HashMap<&str, usize> = raw
        .tip_files
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_str(), i))
        .collect();
    for (ci, commit) in raw.commits.iter().enumerate().rev() {
        let Some(id) = ids[ci] else { continue };
        for change in &commit.changes {
            let Some(&file) = tracked.get(change.path.as_str()) else {
                continue;
            };
            match &change.kind {
                ChangeKind::Deleted => continue,
                ChangeKind::Modified => {}
                ChangeKind::Added => {
                    tracked.remove(change.path.as_str());
                }
                ChangeKind::Renamed { from } => {
                    tracked.remove(change.path.as_str());
                    tracked.insert(from, file);
                }
            }
            changes[file].push(Change {
                commit: id,
                refs: vec![reference],
            });
        }
    }
    for (path, changes) in raw.tip_files.iter().zip(changes) {
        builder.add_file(path, changes);
    }
    builder.build()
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

    fn raw(commits: Vec<Vec<PathChange>>, tip_files: &[&str]) -> RawHistory {
        RawHistory {
            project: "demo".into(),
            reference: 0,
            refs: vec!["main".into()],
            commits: commits
                .into_iter()
                .enumerate()
                .map(|(i, changes)| {
                    let who = Identity {
                        name: format!("dev{i}"),
                        email: format!("dev{i}@x"),
                    };
                    RawCommit {
                        commit: Commit {
                            sha: format!("c{i}"),
                            author: who.clone(),
                            committer: who,
                            authored_date: format!("2020-01-{:02} 00:00:00", i + 1),
                            committed_date: format!("2020-01-{:02} 00:00:00", i + 1),
                        },
                        refs: vec![0],
                        root: i == 0,
                        shallow: false,
                        changes,
                    }
                })
                .collect(),
            mailmap: None,
            tip_files: tip_files.iter().map(|&p| p.to_owned()).collect(),
        }
    }

    fn change(path: &str, kind: ChangeKind, added: u32, removed: u32) -> PathChange {
        PathChange {
            path: path.into(),
            kind,
            added,
            removed,
        }
    }

    fn shas(h: &History) -> Vec<(&str, Vec<&str>)> {
        h.files
            .iter()
            .map(|f| {
                let shas = f
                    .changes
                    .iter()
                    .map(|c| h.commit(c.commit).sha.as_str())
                    .collect();
                (f.path.as_str(), shas)
            })
            .collect()
    }

    #[test]
    fn fixed_resolve_follows_renames_from_the_tip_tree() {
        use ChangeKind::*;
        let renamed = |from: &str| Renamed { from: from.into() };
        let h = resolve(&raw(
            vec![
                vec![change("a.py", Added, 3, 0), change("old.txt", Added, 1, 0)],
                vec![
                    change("a.py", Modified, 0, 1),
                    change("old.txt", Deleted, 0, 1),
                ],
                vec![change("b.py", renamed("a.py"), 2, 0)],
                // The path a.py is reused by a new file.
                vec![
                    change("a.py", Added, 1, 0),
                    change("caf\u{e9}", Added, 1, 0),
                ],
                vec![change("b.py", Modified, 1, 1)],
            ],
            &["a.py", "b.py", "caf\u{e9}", "untouched"],
        ));
        assert_eq!(h.project, "demo");
        assert_eq!(
            shas(&h),
            [
                ("a.py", vec!["c3"]),
                // A change that only removes lines counts like any other.
                ("b.py", vec!["c4", "c2", "c1", "c0"]),
                ("caf\u{e9}", vec!["c3"]),
                ("untouched", vec![]),
            ]
        );
        assert_eq!(h.files[1].changes[0].refs, [0]);
    }

    /// A history read with every ref resolves like one read with only the
    /// analyzed ref.
    #[test]
    fn fixed_resolve_ignores_other_refs() {
        use ChangeKind::*;
        let one = raw(
            vec![
                vec![change("a.py", Added, 1, 0)],
                vec![change("a.py", Modified, 1, 0)],
            ],
            &["a.py"],
        );
        // The same commits, a feature-branch commit between them, and the
        // analyzed ref second.
        let mut all = one.clone();
        all.refs.insert(0, "feature".into());
        all.reference = 1;
        all.commits[0].refs = vec![0, 1];
        all.commits[1].refs = vec![1];
        let mut side = all.commits[1].clone();
        side.commit.sha = "side".into();
        side.changes = vec![change("a.py", Modified, 2, 0)];
        side.refs = vec![0];
        all.commits.insert(1, side);
        assert_eq!(resolve(&all), resolve(&one));
    }

    #[test]
    fn history_file_round_trip_and_version_check() {
        let h = raw(vec![vec![change("a", ChangeKind::Added, 1, 0)]], &["a"]);
        let text = h.to_file_json();
        assert!(text.starts_with(r#"{"format":"busfactor-rs-history","version":1,"#));
        assert_eq!(RawHistory::from_file_json(&text).unwrap(), h);
        let newer = text.replace(r#""version":1"#, r#""version":2"#);
        assert!(matches!(
            RawHistory::from_file_json(&newer),
            Err(FileError::Version(2))
        ));
        assert!(matches!(
            RawHistory::from_file_json(r#"{"files":[]}"#),
            Err(FileError::NotAHistoryFile)
        ));
    }
}
