//! Gitana's import and export rules, applied to what git reports.
//!
//! Gitana stores one file per path and links renamed paths. Its export
//! lists the files changed in the exported ref, minus files it considers
//! deleted and files that were ever renamed away, and gives each file the
//! changes of its whole rename chain.

use std::collections::HashSet;

use indexmap::IndexMap;

use crate::compat::GitanaUsers;
use crate::history::{Change, ChangeKind, CommitId, History, HistoryBuilder, RawHistory, RefId};

/// The project name in every Gitana export: the repository alias the old
/// podman setup passed.
pub const PROJECT: &str = "target_repo";

#[derive(Default)]
struct GitanaFile {
    /// (commit index, Gitana status is "deleted"), one per commit.
    mods: Vec<(usize, bool)>,
    /// (previous file, commit of the rename).
    renamed_from: Vec<(usize, usize)>,
}

/// Where Gitana's export stopped: the first file whose history holds a
/// commit whose author or committer got no user id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportStop {
    pub file: String,
    pub commit: String,
}

/// Applies Gitana's rules to a raw history.
pub fn resolve(raw: &RawHistory) -> History {
    resolve_with_stop(raw).0
}

/// [`resolve`], and where Gitana's export stopped early, if it did.
///
/// Files keep the order in which their paths first appear, oldest commit
/// first; Gitana's order (MySQL ids from parallel imports per ref) is close
/// to that. Paths are compared case-sensitively; Gitana's MySQL collation
/// would merge paths that differ only in case.
pub fn resolve_with_stop(raw: &RawHistory) -> (History, Option<ExportStop>) {
    let mut files: IndexMap<&str, GitanaFile> = IndexMap::new();
    let mut renamed_away: HashSet<usize> = HashSet::new();

    for (ci, commit) in raw.commits.iter().enumerate() {
        for change in &commit.changes {
            // Gitana parses `git show` headers; paths git quotes (non-ASCII,
            // control characters, quotes, backslashes) never match a file.
            if quoted_by_git(&change.path) {
                continue;
            }
            match &change.kind {
                // Gitana lists the paths `git show` prints, which for a
                // shallow boundary is the whole tree as new, and diffs each
                // against the real parent: deletions and the old side of
                // renames never show.
                ChangeKind::Deleted if commit.shallow => {}
                ChangeKind::Renamed { .. } if commit.shallow => {
                    add_mod(&mut files, &change.path, ci, false);
                }
                ChangeKind::Renamed { from } => {
                    if quoted_by_git(from) {
                        continue;
                    }
                    // Only the rename is recorded, not edits made with it.
                    let current = add_mod(&mut files, &change.path, ci, false);
                    let previous = files.entry(from.as_str());
                    let previous = (previous.index(), previous.or_default()).0;
                    if previous != current {
                        files[current].renamed_from.push((previous, ci));
                        renamed_away.insert(previous);
                    }
                }
                kind => {
                    // Gitana's status from `--numstat`: a change that only
                    // removes lines counts as a deletion.
                    let deleted = !commit.root
                        && change.added == 0
                        && (change.removed > 0 || *kind == ChangeKind::Deleted);
                    add_mod(&mut files, &change.path, ci, deleted);
                }
            }
        }
    }

    let reference = raw.ref_name(raw.reference);
    let mut builder = HistoryBuilder::new(PROJECT, reference);
    let ref_ids: Vec<RefId> = raw.refs.iter().map(|r| builder.ref_id(r)).collect();
    for (ci, commit) in raw.commits.iter().enumerate() {
        let id = builder
            .commit_id(commit.commit.clone())
            .expect("raw commits have unique shas");
        debug_assert_eq!(id as usize, ci);
    }
    builder.mailmap(raw.mailmap.clone());

    // Commits whose author or committer got a NULL user id: the exporter
    // fails on the first file that has one, and writes no further files.
    let mut users = GitanaUsers::default();
    let null_user: Vec<bool> = raw
        .commits
        .iter()
        .map(|c| {
            let author = users.lookup(&c.commit.author).is_none();
            users.lookup(&c.commit.committer).is_none() || author
        })
        .collect();

    let in_ref = |ci: usize| raw.commits[ci].refs.contains(&raw.reference);
    let mut stop = None;
    for (fid, (path, file)) in files.iter().enumerate() {
        if renamed_away.contains(&fid)
            || !file.mods.iter().any(|&(ci, _)| in_ref(ci))
            || deleted_last(raw, file)
        {
            continue;
        }
        let chain = rename_chain(&files, fid, &in_ref);
        let null = chain
            .iter()
            .flat_map(|&id| &files[id].mods)
            .find(|&&(ci, _)| null_user[ci]);
        if let Some(&(ci, _)) = null {
            stop = Some(ExportStop {
                file: (*path).to_owned(),
                commit: raw.commits[ci].commit.sha.clone(),
            });
            break;
        }
        let mut changes = Vec::new();
        for id in chain {
            for &(ci, _) in &files[id].mods {
                let refs: Vec<RefId> = raw.commits[ci]
                    .refs
                    .iter()
                    .map(|&r| ref_ids[r as usize])
                    .collect();
                changes.push(Change {
                    commit: ci as CommitId,
                    refs,
                });
            }
        }
        // Newest first by authored date; among equal dates, later commits
        // first (MySQL's order among ties is arbitrary).
        changes.sort_by(|a, b| {
            let date = |c: &Change| &raw.commits[c.commit as usize].commit.authored_date;
            date(b).cmp(date(a)).then(b.commit.cmp(&a.commit))
        });
        builder.add_file(*path, changes);
    }
    (builder.build(), stop)
}

fn add_mod<'a>(
    files: &mut IndexMap<&'a str, GitanaFile>,
    path: &'a str,
    ci: usize,
    deleted: bool,
) -> usize {
    let entry = files.entry(path);
    let index = entry.index();
    let file = entry.or_default();
    // UNIQUE (commit_id, file_id): the first modification per commit stays.
    if !file.mods.iter().any(|&(c, _)| c == ci) {
        file.mods.push((ci, deleted));
    }
    index
}

/// Gitana drops a file whose latest "deleted" change (by committed date) is
/// newer than its latest other change.
fn deleted_last(raw: &RawHistory, file: &GitanaFile) -> bool {
    let date = |ci: usize| raw.commits[ci].commit.committed_date.as_str();
    let last = |deleted: bool| {
        file.mods
            .iter()
            .filter(|m| m.1 == deleted)
            .map(|m| date(m.0))
            .max()
    };
    matches!((last(true), last(false)), (Some(d), Some(other)) if d > other)
}

/// The file and every file it was renamed from within the ref, transitively,
/// keeping those with a change in the ref.
fn rename_chain(
    files: &IndexMap<&str, GitanaFile>,
    start: usize,
    in_ref: &impl Fn(usize) -> bool,
) -> Vec<usize> {
    let mut seen = vec![start];
    let mut todo = vec![start];
    while let Some(id) = todo.pop() {
        for &(previous, ci) in &files[id].renamed_from {
            if in_ref(ci) && !seen.contains(&previous) {
                seen.push(previous);
                todo.push(previous);
            }
        }
    }
    seen.retain(|&id| files[id].mods.iter().any(|&(ci, _)| in_ref(ci)));
    seen
}

/// Whether `git` prints the path quoted (`core.quotePath`, the default).
fn quoted_by_git(path: &str) -> bool {
    path.bytes()
        .any(|b| !(0x20..0x7f).contains(&b) || b == b'"' || b == b'\\')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{Commit, Identity, PathChange, RawCommit};

    fn change(path: &str, kind: ChangeKind, added: u32, removed: u32) -> PathChange {
        PathChange {
            path: path.into(),
            kind,
            added,
            removed,
        }
    }

    /// Commits one per day, oldest first, all in ref 0 ("main"); the last
    /// one also in ref 1 ("v1") when `tagged`.
    fn raw(commits: Vec<Vec<PathChange>>) -> RawHistory {
        let who = Identity {
            name: "a".into(),
            email: "a@x".into(),
        };
        let n = commits.len();
        RawHistory {
            project: "demo".into(),
            reference: 0,
            refs: vec!["main".into(), "v1".into()],
            commits: commits
                .into_iter()
                .enumerate()
                .map(|(i, changes)| RawCommit {
                    commit: Commit {
                        sha: format!("c{i}"),
                        author: who.clone(),
                        committer: who.clone(),
                        authored_date: format!("2020-01-{:02} 00:00:00", i + 1),
                        committed_date: format!("2020-01-{:02} 00:00:00", i + 1),
                    },
                    refs: if i + 1 == n { vec![0] } else { vec![0, 1] },
                    root: i == 0,
                    shallow: false,
                    changes,
                })
                .collect(),
            mailmap: None,
            tip_files: Vec::new(),
        }
    }

    fn files(h: &History) -> Vec<(String, Vec<String>)> {
        h.files
            .iter()
            .map(|f| {
                let shas = f
                    .changes
                    .iter()
                    .map(|c| h.commit(c.commit).sha.clone())
                    .collect();
                (f.path.clone(), shas)
            })
            .collect()
    }

    #[test]
    fn renames_merge_the_chain_and_hide_the_old_path() {
        let h = resolve(&raw(vec![
            vec![change("a.py", ChangeKind::Added, 3, 0)],
            vec![change("a.py", ChangeKind::Modified, 1, 1)],
            vec![change(
                "b.py",
                ChangeKind::Renamed {
                    from: "a.py".into(),
                },
                5,
                0,
            )],
        ]));
        assert_eq!(h.project, PROJECT);
        assert_eq!(
            files(&h),
            [("b.py".into(), vec!["c2".into(), "c1".into(), "c0".into()])]
        );
        // Changes carry every ref of their commit.
        assert_eq!(h.files[0].changes[1].refs.len(), 2);
    }

    #[test]
    fn a_last_change_that_only_removes_lines_drops_the_file() {
        let h = resolve(&raw(vec![
            vec![
                change("keep.txt", ChangeKind::Added, 2, 0),
                change("shrunk.txt", ChangeKind::Added, 2, 0),
                change("gone.txt", ChangeKind::Added, 2, 0),
            ],
            vec![
                change("keep.txt", ChangeKind::Modified, 1, 1),
                change("shrunk.txt", ChangeKind::Modified, 0, 1),
                change("gone.txt", ChangeKind::Deleted, 0, 2),
            ],
        ]));
        assert_eq!(files(&h).len(), 1);
        assert_eq!(h.files[0].path, "keep.txt");
    }

    #[test]
    fn quoted_paths_get_no_changes() {
        let h = resolve(&raw(vec![
            vec![change("ok", ChangeKind::Added, 1, 0)],
            vec![
                change("ok", ChangeKind::Modified, 1, 1),
                change("caf\u{e9}", ChangeKind::Added, 1, 0),
            ],
        ]));
        assert_eq!(files(&h), [("ok".into(), vec!["c1".into(), "c0".into()])]);
    }
}
