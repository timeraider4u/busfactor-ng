//! Validation steps 1 and 2 of the migration plan.
//!
//! Step 1: `compute --legacy-json` must reproduce the old tool's JSON files
//! from Gitana's `repo_data.json`. Step 2: `export` must produce, from a
//! clone made as the old setup made it, the same files with the same change
//! lists as Gitana's `repo_data.json`. End to end (M3): `analyze` on that
//! clone must give the old files.
//!
//! Python 2 dict order and MySQL made the order of ties and of files
//! arbitrary, so those are compared as sets. Numbers must be equal exactly.
//!
//! `fixtures/busfactor` is committed and always checked. The baseline runs
//! live in the git-ignored `baselines/runs/` (copied from the old podman
//! setup's `old-busfactor-podman/output/`, which a new podman run can
//! overwrite), mirrors of their repositories in `baselines/repos/` (made by
//! `scripts/baseline-repos.sh`); each is checked when present. A missing one
//! is skipped and listed in `parity-skipped-<test>.txt` under
//! `CARGO_TARGET_TMPDIR`, which `scripts/check.sh` reports; with
//! `BUSFACTOR_REQUIRE_BASELINES=1` it fails the test instead.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use serde_json::Value;

/// The six files the baselines kept (`.references.json` was not copied out).
const OUTPUTS: [&str; 6] = [
    "files.json",
    "dirs.json",
    "exts.json",
    "user_relevance.json",
    "extension_relevance.json",
    "project_info.json",
];

struct Baseline {
    run: &'static str,
    /// The metric of the run; all used X = 1/D and Y = 0.5.
    metric: &'static str,
    /// Mirror `<repo>.git` under `baselines/repos/`.
    repo: &'static str,
    reference: &'static str,
    /// The run's clone depth.
    depth: Option<u32>,
}

const fn baseline(
    run: &'static str,
    metric: &'static str,
    repo: &'static str,
    reference: &'static str,
) -> Baseline {
    let depth = match repo.as_bytes() {
        b"busfactor" => None,
        _ => Some(500),
    };
    Baseline {
        run,
        metric,
        repo,
        reference,
        depth,
    }
}

/// Runs whose result from git is known to differ from the baseline.
const KNOWN_DIFFERENCES: [(&str, &str); 1] = [(
    "django",
    "Gitana's export aborted at a commit without author email; which files \
     it wrote before that depended on its parallel import order",
)];

const BASELINES: [Baseline; 7] = [
    baseline("busfactor", "last-change", "busfactor", "origin/master"),
    baseline(
        "busfactor-backup",
        "last-change",
        "busfactor",
        "origin/master",
    ),
    baseline("django", "last-change", "django", "origin/stable/5.2.x"),
    baseline(
        "pytest",
        "weighted-distinct-changes",
        "pytest",
        "origin/9.2.x",
    ),
    baseline(
        "pytest-distinct-change",
        "distinct-changes",
        "pytest",
        "origin/9.2.x",
    ),
    baseline(
        "pytest-last-change",
        "last-change",
        "pytest",
        "origin/9.2.x",
    ),
    baseline(
        "pytest-weighted-distinct-change",
        "weighted-distinct-changes",
        "pytest",
        "origin/9.2.x",
    ),
];

/// Missing baselines of one test: each is reported, or fails the test when
/// `BUSFACTOR_REQUIRE_BASELINES=1`.
struct Skips {
    test: &'static str,
    lines: Vec<String>,
}

impl Skips {
    fn new(test: &'static str) -> Self {
        Self {
            test,
            lines: Vec::new(),
        }
    }

    fn missing(&mut self, what: String) {
        if std::env::var("BUSFACTOR_REQUIRE_BASELINES").is_ok_and(|v| v == "1") {
            panic!("{}: {what} (BUSFACTOR_REQUIRE_BASELINES=1)", self.test);
        }
        eprintln!("skipped {what}");
        self.lines.push(format!("{}: {what}\n", self.test));
    }
}

/// Writes the report, empty when nothing was skipped, for `scripts/check.sh`.
impl Drop for Skips {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("parity-skipped-{}.txt", self.test));
        std::fs::write(&path, self.lines.concat())
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    }
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(dir: &Path, name: &str) -> Value {
    let path = dir.join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn s(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}

/// A bus factor as a set of (author, knowledge bits).
type BusFactor = BTreeSet<(String, u64)>;

fn bus_factor(v: &Value) -> BusFactor {
    v.as_array()
        .expect("bus_factor is a list")
        .iter()
        .map(|e| (s(&e["author"]), e["knowledge"].as_f64().unwrap().to_bits()))
        .collect()
}

/// Entries keyed by name, with their `ref` (if any) and bus factor.
fn groups(v: &Value) -> BTreeMap<String, (Option<String>, BusFactor)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let reference = e.get("ref").map(s);
            (s(&e["name"]), (reference, bus_factor(&e["bus_factor"])))
        })
        .collect()
}

fn assert_same(run: &str, expected_dir: &Path, actual_dir: &Path) {
    let get = |dir: &Path, file: &str| {
        let key = file.trim_end_matches(".json");
        read(dir, file)[key].clone()
    };
    for file in OUTPUTS {
        let (old, new) = (get(expected_dir, file), get(actual_dir, file));
        let what = format!("{run}/{file}");
        match file {
            // File order is the input order and therefore stable.
            "files.json" => {
                let by_path = |v: &Value| -> BTreeMap<String, Value> {
                    v.as_array()
                        .unwrap()
                        .iter()
                        .map(|f| (format!("{}{}", f["dirs"][0], f["name"]), f.clone()))
                        .collect()
                };
                let (old, new) = (by_path(&old), by_path(&new));
                assert_eq!(
                    old.keys().collect::<Vec<_>>(),
                    new.keys().collect::<Vec<_>>(),
                    "{what}: files"
                );
                for (path, o) in &old {
                    let n = &new[path];
                    for key in ["name", "dirs", "ext", "ref", "type"] {
                        assert_eq!(o[key], n[key], "{what}: {key} of {path}");
                    }
                    assert_eq!(
                        bus_factor(&o["bus_factor"]),
                        bus_factor(&n["bus_factor"]),
                        "{what}: bus factor of {path}"
                    );
                }
            }
            "dirs.json" | "exts.json" => assert_eq!(groups(&old), groups(&new), "{what}"),
            "user_relevance.json" => {
                let users = |v: &Value| -> BTreeMap<String, (u64, String)> {
                    v.as_array()
                        .unwrap()
                        .iter()
                        .map(|u| {
                            let k = u["knowledge"].as_f64().unwrap();
                            (s(&u["name"]), (k.to_bits(), s(&u["status"])))
                        })
                        .collect()
                };
                assert_eq!(users(&old), users(&new), "{what}");
            }
            // Top three by file count: with a tie at the cut, any of the tied
            // extensions may be listed, with the cut's percentage.
            "extension_relevance.json" => {
                let pct = |v: &Value| -> Vec<(String, f64)> {
                    v.as_array()
                        .unwrap()
                        .iter()
                        .map(|e| (s(&e["name"]), e["percentage"].as_f64().unwrap()))
                        .collect()
                };
                let (old, new) = (pct(&old), pct(&new));
                let numbers = |l: &[(String, f64)]| l.iter().map(|e| e.1).collect::<Vec<_>>();
                assert_eq!(numbers(&old), numbers(&new), "{what}");
                let cut = old.last().map(|e| e.1);
                for (name, p) in &new {
                    let expected = old.iter().find(|e| &e.0 == name).map(|e| e.1).or(cut);
                    assert_eq!(expected, Some(*p), "{what}: {name}");
                }
            }
            _ => assert_eq!(old, new, "{what}"),
        }
    }
}

/// Computes from `input` and compares with the run's files in `expected`.
fn check(run: &str, metric: &str, input: &Path, expected: &Path) {
    let out = tempdir(run);
    Command::cargo_bin("busfactor-rs")
        .unwrap()
        .args(["compute", "--metric", metric, "--legacy-json"])
        .arg(input)
        .arg("--output")
        .arg(&out)
        .assert()
        .success();
    assert_same(run, expected, &out);
    assert!(out.join(".references.json").is_file());
    std::fs::remove_dir_all(&out).unwrap();
}

fn tempdir(run: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("parity-{run}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// Per file path: changes grouped by authored date (newest first), each
/// group sorted, as (sha, author, committer, copies).
type ChangeLists = BTreeMap<String, Vec<(String, Vec<(String, String, String, usize)>)>>;

fn change_lists(repo_data: &Path) -> ChangeLists {
    let text = std::fs::read_to_string(repo_data).unwrap();
    let h = busfactor_rs_core::legacy::read_repo_data(&text).unwrap();
    let mut out = ChangeLists::new();
    for file in &h.files {
        let mut groups: Vec<(String, Vec<_>)> = Vec::new();
        for change in &file.changes {
            let c = h.commit(change.commit);
            let entry = (
                c.sha.clone(),
                c.author.name.clone(),
                c.committer.name.clone(),
                change.refs.len(),
            );
            match groups.last_mut() {
                Some((date, group)) if *date == c.authored_date => group.push(entry),
                _ => groups.push((c.authored_date.clone(), vec![entry])),
            }
        }
        for (_, group) in &mut groups {
            group.sort();
        }
        out.insert(file.path.clone(), groups);
    }
    out
}

#[test]
fn committed_busfactor_fixture() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/busfactor");
    check(
        "fixture-busfactor",
        "last-change",
        &dir.join("repo_data.json"),
        &dir,
    );
}

/// Step 1.
#[test]
fn local_baseline_runs() {
    let root = workspace().join("baselines/runs");
    let mut skips = Skips::new("local_baseline_runs");
    for b in BASELINES {
        let dir = root.join(b.run);
        let input = dir.join("repo_data.json");
        if input.is_file() {
            check(b.run, b.metric, &input, &dir);
        } else {
            skips.missing(format!("{0}: no baselines/runs/{0}", b.run));
        }
    }
}

/// The `file://` URL of a baseline mirror and the clone options of its run.
fn source_args(b: &Baseline, mirror: &Path) -> Vec<String> {
    let mut args = vec![
        format!("file://{}", mirror.canonicalize().unwrap().display()),
        "--ref".into(),
        b.reference.into(),
    ];
    if let Some(depth) = b.depth {
        args.extend(["--depth".into(), depth.to_string()]);
    }
    args
}

/// Step 2, and `analyze` end to end.
#[test]
fn local_baseline_runs_from_git() {
    let root = workspace().join("baselines");
    // One export per repository, shared by its runs.
    let mut exported: BTreeMap<&str, PathBuf> = BTreeMap::new();
    let mut skips = Skips::new("local_baseline_runs_from_git");
    for b in BASELINES {
        let expected = root.join("runs").join(b.run);
        let mirror = root.join("repos").join(format!("{}.git", b.repo));
        if let Some((_, why)) = KNOWN_DIFFERENCES.iter().find(|(run, _)| *run == b.run) {
            eprintln!("skipped {} from git: {why}", b.run);
            continue;
        }
        if !expected.join("repo_data.json").is_file() || !mirror.is_dir() {
            skips.missing(format!("{} from git: baseline or mirror missing", b.run));
            continue;
        }
        let json = exported.entry(b.repo).or_insert_with(|| {
            let out = tempdir(&format!("{}-git", b.repo));
            std::fs::create_dir_all(&out).unwrap();
            let json = out.join("repo_data.json");
            Command::cargo_bin("busfactor-rs")
                .unwrap()
                .arg("--quiet")
                .arg("export")
                .args(source_args(&b, &mirror))
                .arg("--legacy-json")
                .arg(&json)
                .assert()
                .success();
            json
        });
        let (old, new) = (
            change_lists(&expected.join("repo_data.json")),
            change_lists(json),
        );
        assert_eq!(
            old.keys().collect::<Vec<_>>(),
            new.keys().collect::<Vec<_>>(),
            "{}: file set",
            b.run
        );
        for (path, changes) in &old {
            assert_eq!(changes, &new[path], "{}: changes of {path}", b.run);
        }

        let out = tempdir(&format!("{}-analyze", b.run));
        Command::cargo_bin("busfactor-rs")
            .unwrap()
            .args(["--quiet", "analyze", "--metric", b.metric])
            .args(source_args(&b, &mirror))
            .arg("--output")
            .arg(&out)
            .assert()
            .success();
        assert_same(b.run, &expected, &out);
        std::fs::remove_dir_all(&out).unwrap();
    }
}
