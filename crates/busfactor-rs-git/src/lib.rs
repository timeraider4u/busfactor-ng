//! Git history extraction with gix into a [`RawHistory`]. Native only.
//!
//! Reports what git says, the way Gitana collected it:
//! - refs are the remote-tracking branches (without `<remote>/HEAD`) and the
//!   tags, named `origin/main` and `v1.0` as GitPython names them; a
//!   repository without remote-tracking branches uses its local ones;
//! - each commit lists every ref whose history contains it;
//! - changes are taken against the only parent, with git's default rename
//!   detection (50% similarity, no copies, at most 400 candidates as in
//!   git 2.20); merges report none, a root commit adds its whole tree, a
//!   commit at a shallow boundary is diffed against its parent if another
//!   ref brought that in, and reports none otherwise;
//! - line counts follow `git diff --numstat`.
//!
//! [`Refs::One`] reads only the analyzed ref instead (fixed mode, D10).

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use busfactor_rs_core::history::{
    ChangeKind, Commit, Identity, PathChange, RawCommit, RawHistory, RefId,
};
use gix::bstr::ByteSlice;
use gix::diff::blob::{Algorithm, Diff, InternedInput, sources::byte_lines};
use gix::object::tree::EntryKind;
use gix::object::tree::diff::ChangeDetached;
use gix::{ObjectId, Repository};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{context}: {source}")]
    Git {
        context: String,
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("no branches or tags in {0}")]
    NoRefs(String),
    #[error("ref {wanted:?} not found; available: {available}")]
    UnknownRef { wanted: String, available: String },
    #[error("no default ref in {0}: pass one")]
    NoDefaultRef(String),
}

/// Adds context to any gix error.
trait Context<T> {
    fn context(self, what: impl FnOnce() -> String) -> Result<T, Error>;
}

impl<T, E: std::error::Error + Send + Sync + 'static> Context<T> for Result<T, E> {
    fn context(self, what: impl FnOnce() -> String) -> Result<T, Error> {
        self.map_err(|e| Error::Git {
            context: what(),
            source: Box::new(e),
        })
    }
}

/// What to fetch when cloning.
#[derive(Debug, Clone, Default)]
pub struct CloneOptions {
    /// Fetch only this branch of the remote, as `git clone --single-branch
    /// --branch`, with the tags in its history. All branches when `None`.
    pub branch: Option<String>,
    /// Fetch only this many commits of each ref, as `git clone --depth`.
    pub depth: Option<NonZeroU32>,
    /// Fetch tags: with `branch`, those in its history; otherwise all.
    pub tags: bool,
}

/// What a running clone is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneProgress {
    /// gix's name for the current task, such as "read pack".
    pub task: String,
    /// Steps done, such as objects received.
    pub done: usize,
    /// Steps in all, when known.
    pub total: Option<usize>,
    /// `done` (and `total`) with their unit, such as "1.2 MB" or "5 of 10".
    pub amount: String,
}

/// How often [`clone_with_progress`] reports.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Clones `url` into `dest` without checking out files; `extract` reads
/// the result.
pub fn clone(url: &str, dest: &Path, options: &CloneOptions) -> Result<(), Error> {
    clone_with_progress(url, dest, options, &mut |_| {})
}

/// [`clone`], calling `progress` about every 100 ms with the task gix is
/// working on.
pub fn clone_with_progress(
    url: &str,
    dest: &Path,
    options: &CloneOptions,
    progress: &mut dyn FnMut(&CloneProgress),
) -> Result<(), Error> {
    use gix::progress::prodash::tree::Root;

    let root = Root::new();
    let item = root.add_child("clone");
    std::thread::scope(|scope| {
        let fetch = scope.spawn(move || fetch(url, dest, options, item));
        let mut tasks = Vec::new();
        let mut last = None;
        while !fetch.is_finished() {
            std::thread::sleep(PROGRESS_INTERVAL);
            root.sorted_snapshot(&mut tasks);
            // The newest task that counts something.
            let current = tasks.iter().rev().find_map(|(_, task)| {
                let value = task.progress.as_ref()?;
                let done = value.step.load(Ordering::Relaxed);
                let amount = match &value.unit {
                    Some(unit) => unit.display(done, value.done_at, None).to_string(),
                    None => match value.done_at {
                        Some(total) => format!("{done} of {total}"),
                        None => done.to_string(),
                    },
                };
                Some(CloneProgress {
                    task: task.name.clone(),
                    done,
                    total: value.done_at,
                    amount,
                })
            });
            if let Some(step) = current.as_ref().filter(|_| current != last) {
                progress(step);
                last = current;
            }
        }
        fetch.join().expect("the clone thread does not panic")
    })
}

fn fetch(
    url: &str,
    dest: &Path,
    options: &CloneOptions,
    progress: impl gix::NestedProgress + 'static,
) -> Result<(), Error> {
    use gix::remote::Direction;
    use gix::remote::fetch::{Shallow, Tags};

    let mut prepare = gix::prepare_clone(url, dest).context(|| format!("cloning {url}"))?;
    if let Some(depth) = options.depth {
        prepare = prepare.with_shallow(Shallow::DepthAtRemote(depth));
    }
    let tags = match (options.tags, &options.branch) {
        (false, _) => Tags::None,
        (true, Some(_)) => Tags::Included,
        (true, None) => Tags::All,
    };
    let branch = options.branch.clone();
    if let Some(branch) = &branch {
        prepare = prepare
            .with_ref_name(Some(branch.as_str()))
            .context(|| format!("branch {branch}"))?;
    }
    prepare = prepare.configure_remote(move |mut remote| {
        if let Some(branch) = &branch {
            let spec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
            remote.replace_refspecs([spec.as_str()], Direction::Fetch)?;
        }
        Ok(remote.with_fetch_tags(tags))
    });
    let interrupt = AtomicBool::new(false);
    let (repo, _) = prepare
        .fetch_only(progress, &interrupt)
        .context(|| format!("fetching {url}"))?;
    point_origin_head(&repo)
}

/// Makes `origin/HEAD` name the remote's default branch, as `git clone`
/// does. gix stores only its commit id, which says nothing about the branch;
/// the clone's own `HEAD` names it.
fn point_origin_head(repo: &Repository) -> Result<(), Error> {
    use gix::refs::transaction::{Change, LogChange, PreviousValue, RefEdit};
    use gix::refs::{FullName, Target};

    let Some(head) = repo.head_name().context(|| "reading HEAD".into())? else {
        return Ok(());
    };
    let Some(branch) = head
        .as_bstr()
        .to_str_lossy()
        .strip_prefix("refs/heads/")
        .map(str::to_owned)
    else {
        return Ok(());
    };
    let tracking = format!("refs/remotes/origin/{branch}");
    if repo
        .try_find_reference(tracking.as_str())
        .context(|| format!("looking up {tracking}"))?
        .is_none()
    {
        return Ok(());
    }
    let target = FullName::try_from(tracking.as_str()).context(|| format!("naming {tracking}"))?;
    let name =
        FullName::try_from("refs/remotes/origin/HEAD").context(|| "naming origin/HEAD".into())?;
    repo.edit_reference(RefEdit {
        change: Change::Update {
            log: LogChange::default(),
            expected: PreviousValue::Any,
            new: Target::Symbolic(target),
        },
        name,
        deref: false,
    })
    .context(|| "writing refs/remotes/origin/HEAD".into())?;
    Ok(())
}

/// Git's rename limit before 2.33, as in the baseline container (git 2.20).
const RENAME_LIMIT: usize = 400;
/// Git looks for NUL bytes in this many leading bytes to call content binary.
const BINARY_PROBE: usize = 8000;

/// Which refs to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refs {
    /// Every branch and tag, as Gitana did (legacy mode). The analyzed ref
    /// is one of them, `origin/HEAD`'s target by default.
    All,
    /// Only the analyzed ref (fixed mode): any revision git understands,
    /// `HEAD` by default.
    One,
}

/// A number that changes when a branch, a tag, `HEAD` or the shallow
/// boundary of the repository at `path` changes, and with them what
/// [`extract_with_progress`] would read.
pub fn refs_fingerprint(path: &Path) -> Result<u64, Error> {
    use std::hash::{DefaultHasher, Hash, Hasher};

    let shown = path.display().to_string();
    let repo = gix::open(path).context(|| format!("opening {shown}"))?;
    let mut hasher = DefaultHasher::new();
    let platform = repo.references().context(|| "listing refs".into())?;
    for reference in platform.all().context(|| "listing refs".into())? {
        let reference = reference.map_err(|e| Error::Git {
            context: "listing refs".into(),
            source: e,
        })?;
        reference.name().as_bstr().hash(&mut hasher);
        format!("{:?}", reference.target()).hash(&mut hasher);
    }
    if let Ok(head) = repo.head_ref() {
        head.map(|h| h.name().as_bstr().to_owned())
            .hash(&mut hasher);
    }
    let shallow = repo
        .shallow_commits()
        .context(|| "reading .git/shallow".into())?;
    if let Some(commits) = shallow {
        commits.iter().for_each(|c| c.hash(&mut hasher));
    }
    Ok(hasher.finish())
}

/// Reads every ref of the repository at `path`, Gitana's way.
/// `reference` names the ref to analyze, `origin/HEAD`'s target when `None`.
pub fn extract(path: &Path, reference: Option<&str>) -> Result<RawHistory, Error> {
    extract_with_progress(path, reference, Refs::All, &mut |_, _| {})
}

/// Reads the repository at `path`, calling `progress(done, total)` after
/// each commit read.
pub fn extract_with_progress(
    path: &Path,
    reference: Option<&str>,
    which: Refs,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<RawHistory, Error> {
    let shown = path.display().to_string();
    let mut repo = gix::open(path).context(|| format!("opening {shown}"))?;
    repo.object_cache_size_if_unset(64 * 1024 * 1024);

    let (refs, reference) = match which {
        Refs::All => all_refs(&repo, reference, &shown)?,
        Refs::One => (vec![one_ref(&repo, reference)?], 0),
    };

    // Refs per commit; walks stop at shallow boundaries.
    let mut commit_refs: HashMap<ObjectId, Vec<RefId>> = HashMap::new();
    for (id, (name, tip)) in refs.iter().enumerate() {
        let walk = repo
            .rev_walk([*tip])
            .all()
            .context(|| format!("walking {name}"))?;
        for info in walk {
            let info = info.context(|| format!("walking {name}"))?;
            commit_refs.entry(info.id).or_default().push(id as RefId);
        }
    }

    let shallow: HashSet<ObjectId> = repo
        .shallow_commits()
        .context(|| "reading .git/shallow".into())?
        .map(|c| c.iter().copied().collect())
        .unwrap_or_default();

    let total = commit_refs.len();
    let mut commits = Vec::with_capacity(total);
    for (id, refs) in commit_refs {
        commits.push(read_commit(&repo, id, refs, shallow.contains(&id))?);
        progress(commits.len(), total);
    }
    // Gitana walks each ref oldest first.
    commits.sort_by(|a, b| (&a.1, &a.0.commit.sha).cmp(&(&b.1, &b.0.commit.sha)));

    let tip = refs[reference].1;
    Ok(RawHistory {
        project: project_name(&repo),
        reference: reference as RefId,
        refs: refs.into_iter().map(|(name, _)| name).collect(),
        commits: commits.into_iter().map(|(c, _)| c).collect(),
        mailmap: mailmap(&repo, tip)?,
        tip_files: tree_files(&repo, tip)?,
    })
}

/// Every branch and tag, and the index of the one to analyze.
fn all_refs(
    repo: &Repository,
    reference: Option<&str>,
    shown: &str,
) -> Result<(Vec<(String, ObjectId)>, usize), Error> {
    let refs = list_refs(repo)?;
    if refs.is_empty() {
        return Err(Error::NoRefs(shown.to_owned()));
    }
    let wanted = match reference {
        Some(name) => name.to_owned(),
        None => default_ref(repo, &refs).ok_or_else(|| Error::NoDefaultRef(shown.to_owned()))?,
    };
    let reference = refs
        .iter()
        .position(|(name, _)| *name == wanted)
        .ok_or_else(|| Error::UnknownRef {
            available: refs
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            wanted,
        })?;
    Ok((refs, reference))
}

/// The one ref to analyze, named as given; `HEAD` by default, named after
/// the branch it points to.
fn one_ref(repo: &Repository, reference: Option<&str>) -> Result<(String, ObjectId), Error> {
    let spec = reference.unwrap_or("HEAD");
    let tip = repo
        .rev_parse_single(spec)
        .context(|| format!("resolving {spec}"))?
        .object()
        .context(|| format!("reading {spec}"))?
        .peel_to_commit()
        .context(|| format!("{spec} is not a commit"))?
        .id;
    let name = match reference {
        Some(name) => name.to_owned(),
        None => repo
            .head_name()
            .ok()
            .flatten()
            .map(|n| n.shorten().to_str_lossy().into_owned())
            .unwrap_or_else(|| "HEAD".to_owned()),
    };
    Ok((name, tip))
}

/// Every path in the tree of `tip` that is not a directory, sorted by
/// bytes as git lists them.
fn tree_files(repo: &Repository, tip: ObjectId) -> Result<Vec<String>, Error> {
    let tree = repo
        .find_commit(tip)
        .context(|| format!("reading {tip}"))?
        .tree()
        .context(|| format!("reading the tree of {tip}"))?;
    let mut recorder = gix::traverse::tree::Recorder::default();
    tree.traverse()
        .breadthfirst(&mut recorder)
        .context(|| format!("listing the tree of {tip}"))?;
    let mut paths: Vec<_> = recorder
        .records
        .into_iter()
        .filter(|e| !e.mode.is_tree())
        .map(|e| e.filepath)
        .collect();
    paths.sort();
    Ok(paths
        .into_iter()
        .map(|p| p.to_str_lossy().into_owned())
        .collect())
}

/// Remote-tracking branches and tags with the commit each points to; local
/// branches instead of remote-tracking ones when there are none (a
/// repository that was never cloned).
fn list_refs(repo: &Repository) -> Result<Vec<(String, ObjectId)>, Error> {
    let platform = repo.references().context(|| "listing refs".into())?;
    let (mut remote, mut local, mut tags) = (Vec::new(), Vec::new(), Vec::new());
    for reference in platform.all().context(|| "listing refs".into())? {
        let mut reference = reference.map_err(|e| Error::Git {
            context: "listing refs".into(),
            source: e,
        })?;
        let full = reference.name().as_bstr().to_str_lossy().into_owned();
        let (list, name) = if let Some(branch) = full.strip_prefix("refs/remotes/") {
            if branch.ends_with("/HEAD") {
                continue;
            }
            (&mut remote, branch)
        } else if let Some(branch) = full.strip_prefix("refs/heads/") {
            (&mut local, branch)
        } else if let Some(tag) = full.strip_prefix("refs/tags/") {
            (&mut tags, tag)
        } else {
            continue;
        };
        // Tags of trees or blobs have no history.
        if let Ok(commit) = reference.peel_to_commit() {
            list.push((name.to_owned(), commit.id));
        }
    }
    let mut refs = if remote.is_empty() { local } else { remote };
    refs.extend(tags);
    Ok(refs)
}

/// `origin/HEAD`'s target, e.g. `origin/main`; for a repository without
/// remote-tracking branches, the branch `HEAD` is on.
fn default_ref(repo: &Repository, refs: &[(String, ObjectId)]) -> Option<String> {
    let short = |r: gix::Reference<'_>| -> Option<String> {
        let name = r.target().try_name()?.as_bstr().to_str_lossy().into_owned();
        let name = name
            .strip_prefix("refs/remotes/")
            .or_else(|| name.strip_prefix("refs/heads/"))?
            .to_owned();
        refs.iter().any(|(n, _)| *n == name).then_some(name)
    };
    repo.find_reference("refs/remotes/origin/HEAD")
        .ok()
        .and_then(short)
        .or_else(|| repo.find_reference("HEAD").ok().and_then(short))
}

fn project_name(repo: &Repository) -> String {
    let dir = repo.workdir().unwrap_or_else(|| repo.git_dir());
    let name = dir
        .canonicalize()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    name.strip_suffix(".git").unwrap_or(&name).to_owned()
}

fn mailmap(repo: &Repository, tip: ObjectId) -> Result<Option<String>, Error> {
    let tree = repo
        .find_commit(tip)
        .context(|| format!("reading {tip}"))?
        .tree()
        .context(|| format!("reading the tree of {tip}"))?;
    let Some(entry) = tree
        .lookup_entry_by_path(".mailmap")
        .context(|| "looking up .mailmap".into())?
    else {
        return Ok(None);
    };
    let blob = entry.object().context(|| "reading .mailmap".into())?;
    Ok(Some(blob.data.to_str_lossy().into_owned()))
}

/// The commit with its changes, and its committer time for ordering.
fn read_commit(
    repo: &Repository,
    id: ObjectId,
    refs: Vec<RefId>,
    at_shallow_boundary: bool,
) -> Result<(RawCommit, i64), Error> {
    let commit = repo.find_commit(id).context(|| format!("reading {id}"))?;
    let author = commit.author().context(|| format!("decoding {id}"))?;
    let committer = commit.committer().context(|| format!("decoding {id}"))?;
    let parents: Vec<ObjectId> = commit.parent_ids().map(|p| p.detach()).collect();
    let tree = commit
        .tree()
        .context(|| format!("reading the tree of {id}"))?;

    let root = parents.is_empty();
    let changes = match parents.as_slice() {
        [] => tree_changes(repo, None, &tree)?,
        [parent] if repo.has_object(parent) => {
            let parent_tree = repo
                .find_commit(*parent)
                .context(|| format!("reading the parent of {id}"))?
                .tree()
                .context(|| format!("reading the parent tree of {id}"))?;
            tree_changes(repo, Some(&parent_tree), &tree)?
        }
        _ => Vec::new(),
    };

    let committed = committer.seconds();
    let raw = RawCommit {
        commit: Commit {
            sha: id.to_string(),
            author: identity(&author),
            committer: identity(&committer),
            authored_date: format_utc(author.seconds()),
            committed_date: format_utc(committed),
        },
        refs,
        root,
        shallow: at_shallow_boundary,
        changes,
    };
    Ok((raw, committed))
}

fn identity(signature: &gix::actor::SignatureRef<'_>) -> Identity {
    let s = signature.trim();
    Identity {
        name: s.name.to_str_lossy().into_owned(),
        email: s.email.to_str_lossy().into_owned(),
    }
}

fn tree_changes(
    repo: &Repository,
    old: Option<&gix::Tree<'_>>,
    new: &gix::Tree<'_>,
) -> Result<Vec<PathChange>, Error> {
    let rewrites = gix::diff::Rewrites {
        copies: None,
        percentage: Some(0.5),
        limit: RENAME_LIMIT,
        track_empty: false,
    };
    let mut options = gix::diff::Options::default().with_rewrites(Some(rewrites));
    options.track_path();
    let changes = repo
        .diff_tree_to_tree(old, Some(new), options)
        .context(|| format!("diffing tree {}", new.id))?;

    let mut out = Vec::with_capacity(changes.len());
    for change in changes {
        let (path, kind, before, after) = match change {
            ChangeDetached::Addition {
                location,
                entry_mode,
                id,
                ..
            } => (location, ChangeKind::Added, None, Some((entry_mode, id))),
            ChangeDetached::Deletion {
                location,
                entry_mode,
                id,
                ..
            } => (location, ChangeKind::Deleted, Some((entry_mode, id)), None),
            ChangeDetached::Modification {
                location,
                previous_entry_mode,
                previous_id,
                entry_mode,
                id,
            } => (
                location,
                ChangeKind::Modified,
                Some((previous_entry_mode, previous_id)),
                Some((entry_mode, id)),
            ),
            ChangeDetached::Rewrite {
                source_location,
                source_entry_mode,
                source_id,
                location,
                entry_mode,
                id,
                ..
            } => (
                location,
                ChangeKind::Renamed {
                    from: source_location.to_str_lossy().into_owned(),
                },
                Some((source_entry_mode, source_id)),
                Some((entry_mode, id)),
            ),
        };
        let is_tree = |side: &Option<(gix::object::tree::EntryMode, ObjectId)>| {
            side.is_some_and(|(mode, _)| mode.is_tree())
        };
        if is_tree(&before) || is_tree(&after) {
            continue;
        }
        let before = content(repo, before)?;
        let after = content(repo, after)?;
        let (added, removed) = numstat(&before, &after);
        out.push(PathChange {
            path: path.to_str_lossy().into_owned(),
            kind,
            added,
            removed,
        });
    }
    Ok(out)
}

/// What git diffs for a tree entry; a submodule shows as its commit line.
fn content(
    repo: &Repository,
    side: Option<(gix::object::tree::EntryMode, ObjectId)>,
) -> Result<Vec<u8>, Error> {
    let Some((mode, id)) = side else {
        return Ok(Vec::new());
    };
    if mode.kind() == EntryKind::Commit {
        return Ok(format!("Subproject commit {id}\n").into_bytes());
    }
    Ok(repo
        .find_object(id)
        .context(|| format!("reading blob {id}"))?
        .detach()
        .data)
}

/// Added and removed lines as `git diff --numstat` counts them; binary
/// content counts 0 and 0.
fn numstat(before: &[u8], after: &[u8]) -> (u32, u32) {
    let binary = |data: &[u8]| data[..data.len().min(BINARY_PROBE)].contains(&0);
    if binary(before) || binary(after) {
        return (0, 0);
    }
    let input = InternedInput::new(byte_lines(before), byte_lines(after));
    let diff = Diff::compute(Algorithm::Myers, &input);
    (diff.count_additions(), diff.count_removals())
}

/// `YYYY-MM-DD HH:MM:SS` in UTC, as Gitana stored commit times.
fn format_utc(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let secs = seconds.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_dates() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00");
        assert_eq!(format_utc(1_424_557_527), "2015-02-21 22:25:27");
        assert_eq!(format_utc(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(format_utc(-1), "1969-12-31 23:59:59");
    }

    #[test]
    fn numstat_counts_lines_like_git() {
        assert_eq!(numstat(b"", b"a\nb\n"), (2, 0));
        assert_eq!(numstat(b"a\nb\n", b"a\n"), (0, 1));
        assert_eq!(numstat(b"a\nb", b"a\nb\n"), (1, 1));
        assert_eq!(numstat(b"a\0", b"b"), (0, 0));
    }
}
