//! `evaluate`: from legacy to fixed mode one correction at a time, counting
//! the results each correction changes (validation step 3 of the plan).
//!
//! The compat flags flip in order on Gitana's history; the last step swaps
//! that history for git's (one ref, the files at its tip, renames
//! followed). After the last step the numbers are fixed mode's.

use std::collections::BTreeMap;
use std::fmt::Write;

use busfactor_rs_core::compat::Compat;
use busfactor_rs_core::history::History;
use busfactor_rs_core::metric::{self, Expert, Params, Results};

/// The corrections in the order they are applied, each with what it does.
/// A correction: what it does, and how it changes the compat flags.
type Correction = (&'static str, fn(&mut Compat));

const FLAG_STEPS: [Correction; 6] = [
    ("Each change counts once, not once per ref", |c| {
        c.duplicate_changes_per_ref = false
    }),
    ("Committers who authored nothing are no users", |c| {
        c.committers_are_users = false
    }),
    ("A leading run of changes by an empty name counts", |c| {
        c.drop_leading_empty_author = false
    }),
    ("extension_relevance.json lowercases extensions", |c| {
        c.raw_extension_relevance = false
    }),
    ("Decimal rounding instead of Python 2.7's", |c| {
        c.py27_rounding = false
    }),
    (".mailmap and one person per name", |c| {
        c.first_name_per_email = false
    }),
];

const HISTORY_STEP: &str = "Git's history: one ref, its tip's files, renames followed";

/// The levels compared, as in the old output files.
const LEVELS: [&str; 6] = ["files", "dirs", "exts", "users", "top exts", "ref"];

/// Every result as text, per level and name, so two runs compare by key.
type Flat = [BTreeMap<String, String>; 6];

fn flatten(history: &History, results: &Results) -> Flat {
    let experts = |bus_factor: &[Expert]| {
        bus_factor
            .iter()
            .map(|e| format!("{} {}", e.author, e.knowledge))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let groups = |groups: &[metric::Group]| {
        groups
            .iter()
            .map(|g| (g.name.clone(), experts(&g.bus_factor)))
            .collect()
    };
    [
        history
            .files
            .iter()
            .zip(&results.files)
            .map(|(f, b)| (f.path.clone(), experts(b)))
            .collect(),
        groups(&results.dirs),
        groups(&results.exts),
        results
            .users
            .iter()
            .map(|u| {
                let k = u.knowledge.map_or("0".into(), |k| k.to_string());
                let status = if u.in_bus_factor {
                    " (in bus factor)"
                } else {
                    ""
                };
                (u.name.clone(), format!("{k}{status}"))
            })
            .collect(),
        results
            .top_extensions
            .iter()
            .map(|e| (e.name.clone(), e.percentage.to_string()))
            .collect(),
        // One analyzed ref, named differently by the two histories.
        results
            .refs
            .iter()
            .map(|g| ("analyzed ref".to_owned(), experts(&g.bus_factor)))
            .collect(),
    ]
}

#[derive(Default)]
struct Diff {
    changed: Vec<(String, String, String)>,
    added: Vec<(String, String)>,
    removed: Vec<(String, String)>,
}

fn diff(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) -> Diff {
    let mut d = Diff::default();
    for (key, old) in before {
        match after.get(key) {
            Some(new) if new != old => d.changed.push((key.clone(), old.clone(), new.clone())),
            Some(_) => {}
            None => d.removed.push((key.clone(), old.clone())),
        }
    }
    for (key, new) in after {
        if !before.contains_key(key) {
            d.added.push((key.clone(), new.clone()));
        }
    }
    d
}

impl Diff {
    fn cell(&self) -> String {
        let mut parts = Vec::new();
        if !self.changed.is_empty() {
            parts.push(format!("{} changed", self.changed.len()));
        }
        if !self.added.is_empty() {
            parts.push(format!("+{}", self.added.len()));
        }
        if !self.removed.is_empty() {
            parts.push(format!("−{}", self.removed.len()));
        }
        if parts.is_empty() {
            "–".into()
        } else {
            parts.join(", ")
        }
    }

    fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.added.is_empty() && self.removed.is_empty()
    }
}

/// The evaluation as Markdown: a table of changed results per step, then
/// up to `examples` changed entries per step and level.
pub fn run(legacy: &History, fixed: &History, params: &Params, examples: usize) -> String {
    let mut steps: Vec<(&str, &History, Params)> = Vec::new();
    let mut p = Params {
        compat: Compat::LEGACY,
        ..*params
    };
    steps.push(("Legacy mode", legacy, p));
    for (name, apply) in FLAG_STEPS {
        apply(&mut p.compat);
        steps.push((name, legacy, p));
    }
    debug_assert_eq!(p.compat, Compat::FIXED);
    steps.push((HISTORY_STEP, fixed, p));

    let flat: Vec<Flat> = steps
        .iter()
        .map(|(_, h, p)| flatten(h, &metric::compute(h, p)))
        .collect();

    let mut out = String::new();
    let _ = writeln!(
        out,
        "Legacy: {} files on {}. Fixed: {} files on {}. Metric {}, X = {}, Y = {}.\n",
        legacy.files.len(),
        legacy.ref_name(legacy.reference),
        fixed.files.len(),
        fixed.ref_name(fixed.reference),
        params.strategy.name(),
        params
            .thresholds
            .primary
            .map_or("1/D".into(), |x| x.to_string()),
        params.thresholds.secondary,
    );
    let _ = writeln!(out, "| Step | {} |", LEVELS.join(" | "));
    let _ = writeln!(out, "| --- |{}", " --- |".repeat(LEVELS.len()));
    let _ = writeln!(
        out,
        "| {} | {} |",
        steps[0].0,
        flat[0]
            .iter()
            .map(|level| level.len().to_string())
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let mut details = String::new();
    for (i, (name, ..)) in steps.iter().enumerate().skip(1) {
        let diffs: Vec<Diff> = (0..LEVELS.len())
            .map(|l| diff(&flat[i - 1][l], &flat[i][l]))
            .collect();
        let cells: Vec<String> = diffs.iter().map(Diff::cell).collect();
        let _ = writeln!(out, "| {i}. {name} | {} |", cells.join(" | "));

        if examples == 0 || diffs.iter().all(Diff::is_empty) {
            continue;
        }
        let _ = writeln!(details, "\n### {i}. {name}\n");
        for (level, d) in LEVELS.iter().zip(&diffs) {
            for (key, old, new) in d.changed.iter().take(examples) {
                let _ = writeln!(details, "- {level} `{key}`: {old} → {new}");
            }
            for (key, new) in d.added.iter().take(examples) {
                let _ = writeln!(details, "- {level} `{key}` added: {new}");
            }
            for (key, old) in d.removed.iter().take(examples) {
                let _ = writeln!(details, "- {level} `{key}` removed: {old}");
            }
        }
    }
    let untouched = fixed.files.iter().filter(|f| f.changes.is_empty()).count();
    let _ = writeln!(
        out,
        "\nIn the last step, {untouched} of fixed mode's files have no change within the history read (a shallow clone's depth) and so no bus factor."
    );
    out.push_str(&details);
    out
}
