//! Extraction from a small repository built with the git command line.

use std::path::Path;
use std::process::Command;

use busfactor_rs_core::compat::Compat;
use busfactor_rs_core::history::{self, ChangeKind, RawHistory};
use busfactor_rs_core::legacy;
use busfactor_rs_git::Refs;

fn git(dir: &Path, args: &[&str], who: (&str, &str), day: u32) {
    let date = format!("2020-01-{day:02}T12:00:00Z");
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", who.0)
        .env("GIT_AUTHOR_EMAIL", who.1)
        .env("GIT_COMMITTER_NAME", who.0)
        .env("GIT_COMMITTER_EMAIL", who.1)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

const ANN: (&str, &str) = ("Ann", "ann@example.org");
const ANN_LOWER: (&str, &str) = ("ann", "ANN@example.org");
const BOB: (&str, &str) = ("Bob", "bob@example.org");
const CY: (&str, &str) = ("Cy", "cy@example.org");

/// main: c1 (root, Ann) → c2 (Bob) → c3 rename (ann) → merge of side (c4, Cy).
/// Tag v1 at c3; `origin/main` and `origin/HEAD` as after a clone.
fn sample_repo(dir: &Path) {
    let write = |name: &str, data: &[u8]| {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    };
    git(dir, &["init", "-q", "-b", "main"], ANN, 1);
    write("a.txt", b"one\ntwo\nthree\nfour\n");
    write("b.bin", b"\0\x01\x02");
    write("keep.txt", b"x\ny\n");
    git(dir, &["add", "."], ANN, 1);
    git(dir, &["commit", "-q", "-m", "c1"], ANN, 1);

    write("a.txt", b"one\n2\nthree\nfour\n");
    write("keep.txt", b"x\n");
    git(dir, &["commit", "-q", "-am", "c2"], BOB, 2);

    std::fs::create_dir_all(dir.join("src")).unwrap();
    git(dir, &["mv", "a.txt", "src/c.txt"], ANN_LOWER, 3);
    git(dir, &["commit", "-q", "-m", "c3"], ANN_LOWER, 3);
    git(dir, &["tag", "v1"], ANN_LOWER, 3);

    git(dir, &["checkout", "-q", "-b", "side"], CY, 4);
    write("d.txt", b"d\n");
    git(dir, &["add", "d.txt"], CY, 4);
    git(dir, &["commit", "-q", "-m", "c4"], CY, 4);
    git(dir, &["checkout", "-q", "main"], CY, 5);
    git(
        dir,
        &["merge", "-q", "--no-ff", "-m", "merge", "side"],
        CY,
        5,
    );

    git(
        dir,
        &["update-ref", "refs/remotes/origin/main", "main"],
        CY,
        5,
    );
    git(
        dir,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
        CY,
        5,
    );
}

/// Builds the sample in a directory of its own per test.
fn extract_sample(test: &str) -> RawHistory {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("extract-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    sample_repo(&dir);
    busfactor_rs_git::extract(&dir, None).unwrap()
}

#[test]
fn reports_refs_commits_and_changes() {
    let raw = extract_sample("refs");
    assert_eq!(raw.refs, ["origin/main", "v1"]);
    assert_eq!(raw.ref_name(raw.reference), "origin/main");

    let summary: Vec<(String, Vec<u32>, usize)> = raw
        .commits
        .iter()
        .map(|c| {
            (
                c.commit.authored_date.clone(),
                c.refs.clone(),
                c.changes.len(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("2020-01-01 12:00:00".into(), vec![0, 1], 3),
            ("2020-01-02 12:00:00".into(), vec![0, 1], 2),
            ("2020-01-03 12:00:00".into(), vec![0, 1], 1),
            ("2020-01-04 12:00:00".into(), vec![0], 1),
            // The merge reports no changes.
            ("2020-01-05 12:00:00".into(), vec![0], 0),
        ]
    );
    assert!(raw.commits[0].root);

    let c1 = &raw.commits[0].changes;
    let bin = c1.iter().find(|c| c.path == "b.bin").unwrap();
    assert_eq!(
        (bin.kind.clone(), bin.added, bin.removed),
        (ChangeKind::Added, 0, 0)
    );

    let c2 = &raw.commits[1].changes;
    let counts: Vec<_> = c2
        .iter()
        .map(|c| (c.path.as_str(), c.added, c.removed))
        .collect();
    assert_eq!(counts, [("a.txt", 1, 1), ("keep.txt", 0, 1)]);

    let rename = &raw.commits[2].changes[0];
    assert_eq!(rename.path, "src/c.txt");
    assert_eq!(
        rename.kind,
        ChangeKind::Renamed {
            from: "a.txt".into()
        }
    );
}

#[test]
fn resolves_like_gitana() {
    let h = legacy::resolve(&extract_sample("resolve"));
    let files: Vec<(&str, usize)> = h
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.changes.len()))
        .collect();
    // a.txt was renamed away; keep.txt's last change only removed a line.
    assert_eq!(files, [("b.bin", 1), ("src/c.txt", 3), ("d.txt", 1)]);

    // Identities by email: "ann" <ANN@…> is Ann.
    let ids = Compat::LEGACY.identities(&h);
    let renamer = h.files[1].changes[0].commit as usize;
    assert_eq!(ids[renamer][0].name, "Ann");
}

#[test]
fn one_ref_resolves_like_git() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("extract-one");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    sample_repo(&dir);
    let raw =
        busfactor_rs_git::extract_with_progress(&dir, None, Refs::One, &mut |_, _| {}).unwrap();
    // HEAD, named after its branch.
    assert_eq!(raw.refs, ["main"]);
    assert_eq!(raw.commits.len(), 5);
    assert_eq!(raw.tip_files, ["b.bin", "d.txt", "keep.txt", "src/c.txt"]);

    let h = history::resolve(&raw);
    let days: Vec<(&str, Vec<&str>)> = h
        .files
        .iter()
        .map(|f| {
            let days = f
                .changes
                .iter()
                .map(|c| &h.commit(c.commit).authored_date[8..10])
                .collect();
            (f.path.as_str(), days)
        })
        .collect();
    // keep.txt's line removal counts; src/c.txt follows its rename.
    assert_eq!(
        days,
        [
            ("b.bin", vec!["01"]),
            ("d.txt", vec!["04"]),
            ("keep.txt", vec!["02", "01"]),
            ("src/c.txt", vec!["03", "02", "01"]),
        ]
    );
    // No .mailmap: "ann" stays as recorded.
    let ids = Compat::FIXED.identities(&h);
    let renamer = h.files[3].changes[0].commit as usize;
    assert_eq!(ids[renamer][0].name, "ann");

    let named =
        busfactor_rs_git::extract_with_progress(&dir, Some("v1"), Refs::One, &mut |_, _| {})
            .unwrap();
    assert_eq!(named.refs, ["v1"]);
    assert_eq!(named.commits.len(), 3);
}

/// A history file holds every ref; fixed mode resolved from it equals
/// fixed mode on that ref alone.
#[test]
fn fixed_mode_from_all_refs_equals_one_ref() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("extract-all-vs-one");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    sample_repo(&dir);
    for reference in ["origin/main", "v1"] {
        let read = |refs| {
            busfactor_rs_git::extract_with_progress(&dir, Some(reference), refs, &mut |_, _| {})
                .unwrap()
        };
        let all = read(Refs::All);
        assert_eq!(all.refs.len(), 2);
        assert_eq!(history::resolve(&all), history::resolve(&read(Refs::One)));
    }
}

#[test]
fn a_repository_without_remotes_uses_its_local_branches() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("extract-local");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "trunk"], ANN, 1);
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git(&dir, &["add", "a.txt"], ANN, 1);
    git(&dir, &["commit", "-q", "-m", "c1"], ANN, 1);
    git(&dir, &["branch", "other"], ANN, 1);
    git(&dir, &["tag", "v1"], ANN, 1);
    let raw = busfactor_rs_git::extract(&dir, None).unwrap();
    assert_eq!(raw.refs, ["other", "trunk", "v1"]);
    assert_eq!(raw.ref_name(raw.reference), "trunk");
}

#[test]
fn refs_fingerprint_changes_with_the_refs_only() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("extract-fingerprint");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    sample_repo(&dir);
    let fingerprint = || busfactor_rs_git::refs_fingerprint(&dir).unwrap();
    let first = fingerprint();
    // The working tree does not count.
    std::fs::write(dir.join("loose.txt"), "x\n").unwrap();
    assert_eq!(fingerprint(), first);

    git(&dir, &["tag", "v2"], ANN, 6);
    let tagged = fingerprint();
    assert_ne!(tagged, first);
    git(&dir, &["add", "loose.txt"], ANN, 6);
    git(&dir, &["commit", "-q", "-m", "c6"], ANN, 6);
    let committed = fingerprint();
    assert_ne!(committed, tagged);
    git(&dir, &["checkout", "-q", "side"], ANN, 6);
    assert_ne!(fingerprint(), committed);
}

#[test]
fn clone_reports_progress_and_finds_the_default_branch() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("extract-clone-progress");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("origin")).unwrap();
    sample_repo(&dir.join("origin"));
    let url = format!("file://{}", dir.join("origin").display());
    let mut steps = Vec::new();
    busfactor_rs_git::clone_with_progress(
        &url,
        &dir.join("clone"),
        &Default::default(),
        &mut |step| steps.push(step.clone()),
    )
    .unwrap();
    // origin/HEAD names the default branch, as after `git clone`.
    let origin_head = Command::new("git")
        .args(["symbolic-ref", "refs/remotes/origin/HEAD"])
        .current_dir(dir.join("clone"))
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&origin_head.stdout).trim(),
        "refs/remotes/origin/main"
    );
    let raw = busfactor_rs_git::extract(&dir.join("clone"), None).unwrap();
    assert_eq!(raw.refs, ["origin/main", "origin/side"]);
    assert_eq!(raw.ref_name(raw.reference), "origin/main");
    // A clone this small may end before the first report; none is made up.
    assert!(steps.iter().all(|s| s.total.is_none_or(|t| s.done <= t)));
}

#[test]
fn without_origin_head_a_ref_must_be_named() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("extract-no-origin-head");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    sample_repo(&dir);
    // As after `git remote add` and `git fetch`: no origin/HEAD, and HEAD on
    // a branch that is not the remote's default.
    git(
        &dir,
        &["update-ref", "-d", "--no-deref", "refs/remotes/origin/HEAD"],
        CY,
        6,
    );
    git(
        &dir,
        &["update-ref", "refs/remotes/origin/side", "side"],
        CY,
        6,
    );
    git(&dir, &["checkout", "-q", "side"], CY, 6);
    let error = busfactor_rs_git::extract(&dir, None).unwrap_err();
    assert!(
        matches!(error, busfactor_rs_git::Error::NoDefaultRef(_)),
        "{error}"
    );
    let raw = busfactor_rs_git::extract(&dir, Some("origin/side")).unwrap();
    assert_eq!(raw.ref_name(raw.reference), "origin/side");
}
