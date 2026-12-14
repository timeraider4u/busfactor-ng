//! Validation step 1 of the migration plan: `compute --legacy-json` must
//! reproduce the old tool's JSON files from Gitana's `repo_data.json`.
//!
//! Python 2 dict order made the order of ties arbitrary, so lists are
//! compared as sets where the old order carried no meaning. Numbers must be
//! equal exactly.
//!
//! `fixtures/busfactor` is committed and always checked. The other baseline
//! runs live in the git-ignored `old-busfactor-podman/output/` and are
//! checked when present.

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

/// Baseline runs and the metric each was made with (all X = 1/D, Y = 0.5).
const BASELINES: [(&str, &str); 7] = [
    ("busfactor", "last-change"),
    ("busfactor-backup", "last-change"),
    ("django", "last-change"),
    ("pytest", "weighted-distinct-changes"),
    ("pytest-distinct-change", "distinct-changes"),
    ("pytest-last-change", "last-change"),
    (
        "pytest-weighted-distinct-change",
        "weighted-distinct-changes",
    ),
];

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
                let (old, new) = (old.as_array().unwrap(), new.as_array().unwrap());
                assert_eq!(old.len(), new.len(), "{what}: file count");
                for (o, n) in old.iter().zip(new) {
                    for key in ["name", "dirs", "ext", "ref", "type"] {
                        assert_eq!(o[key], n[key], "{what}: {key} of {}", o["name"]);
                    }
                    assert_eq!(
                        bus_factor(&o["bus_factor"]),
                        bus_factor(&n["bus_factor"]),
                        "{what}: bus factor of {:?}{}",
                        o["dirs"][0],
                        o["name"]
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

fn check(run: &str, metric: &str, dir: &Path) {
    let out = tempdir(run);
    Command::cargo_bin("busfactor-rs")
        .unwrap()
        .args(["compute", "--metric", metric, "--legacy-json"])
        .arg(dir.join("repo_data.json"))
        .arg("--output")
        .arg(&out)
        .assert()
        .success();
    assert_same(run, dir, &out);
    assert!(out.join(".references.json").is_file());
    std::fs::remove_dir_all(&out).unwrap();
}

fn tempdir(run: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("parity-{run}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn committed_busfactor_fixture() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/busfactor");
    check("fixture-busfactor", "last-change", &dir);
}

#[test]
fn local_baseline_runs() {
    let root = workspace().join("old-busfactor-podman/output");
    for (run, metric) in BASELINES {
        let dir = root.join(run);
        if dir.join("repo_data.json").is_file() {
            check(run, metric, &dir);
        } else {
            eprintln!("skipped {run}: no baseline at {}", dir.display());
        }
    }
}
