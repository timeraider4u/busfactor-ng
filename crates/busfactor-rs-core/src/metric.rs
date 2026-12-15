//! The four knowledge strategies, X/Y thresholds, aggregation levels and
//! Python 2.7 rounding: `bus_factor_metric.py` of SOM-Research/busfactor.
//!
//! Where the old tool's output depended on Python 2 dict order (ties), this
//! code sorts ties by name. Where it crashed (no author reaches a fixed X),
//! the bus factor is empty (D4). Legacy quirks follow [`Compat`].

use indexmap::{IndexMap, IndexSet};

use crate::compat::Compat;
use crate::history::History;

/// How a file's change list turns into knowledge per author.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Strategy {
    /// The author of the newest change holds all knowledge.
    LastChange,
    /// One point per change.
    MultipleChanges,
    /// One point per run of consecutive changes by the same author.
    DistinctChanges,
    /// Runs as in `DistinctChanges`, weighted 1, 2, 3, … from oldest to newest.
    WeightedDistinctChanges,
}

impl Strategy {
    pub const ALL: [Strategy; 4] = [
        Strategy::LastChange,
        Strategy::MultipleChanges,
        Strategy::DistinctChanges,
        Strategy::WeightedDistinctChanges,
    ];

    pub fn from_name(name: &str) -> Option<Strategy> {
        Strategy::ALL.into_iter().find(|s| s.name() == name)
    }

    /// The old tool's name for the strategy.
    pub fn name(self) -> &'static str {
        match self {
            Strategy::LastChange => "last_change",
            Strategy::MultipleChanges => "multiple_changes",
            Strategy::DistinctChanges => "distinct_changes",
            Strategy::WeightedDistinctChanges => "weighted_distinct_changes",
        }
    }
}

/// The X and Y parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    /// X: share an author needs to be a primary expert. `None` = 1/D, with D
    /// the number of authors of the artifact.
    pub primary: Option<f64>,
    /// Y: share of the primary experts' mean percentage an author needs to be
    /// in the bus factor.
    pub secondary: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            primary: None,
            secondary: 0.5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Params {
    pub strategy: Strategy,
    pub thresholds: Thresholds,
    pub compat: Compat,
}

impl Default for Strategy {
    /// The old GUI's default.
    fn default() -> Self {
        Strategy::LastChange
    }
}

/// An author in a bus factor, with their percentage of the knowledge.
#[derive(Debug, Clone, PartialEq)]
pub struct Expert {
    pub author: String,
    pub knowledge: f64,
}

/// The bus factor of a directory, extension or ref.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    pub bus_factor: Vec<Expert>,
}

/// A user's share of the whole repository's bus-factor knowledge.
#[derive(Debug, Clone, PartialEq)]
pub struct UserShare {
    pub name: String,
    /// `None` for users in no file's bus factor.
    pub knowledge: Option<f64>,
    pub in_bus_factor: bool,
}

/// One of the most common extensions, by file count.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtensionShare {
    pub name: String,
    pub percentage: f64,
}

/// Everything the old tool wrote, before formatting.
#[derive(Debug, Clone, PartialEq)]
pub struct Results {
    /// Parallel to `History::files`.
    pub files: Vec<Vec<Expert>>,
    pub dirs: Vec<Group>,
    pub exts: Vec<Group>,
    pub refs: Vec<Group>,
    pub users: Vec<UserShare>,
    /// The three extensions with the most files, raw as stored.
    pub top_extensions: Vec<ExtensionShare>,
}

type Weights<'a> = IndexMap<&'a str, f64>;

/// Name of the directory group for files without directories.
const ROOT_DIR_FALLBACK: &str = "repository_root";

/// Knowledge per author from a change list given as author names, newest
/// first.
pub fn knowledge<'a>(strategy: Strategy, authors: &[&'a str], compat: &Compat) -> Weights<'a> {
    let mut weights = Weights::new();
    match strategy {
        Strategy::LastChange => {
            if let Some(newest) = authors.first() {
                weights.insert(newest, 1.0);
            }
        }
        Strategy::MultipleChanges => {
            for author in authors {
                *weights.entry(author).or_default() += 1.0;
            }
        }
        Strategy::DistinctChanges => {
            for author in runs(authors.iter().copied(), compat) {
                *weights.entry(author).or_default() += 1.0;
            }
        }
        Strategy::WeightedDistinctChanges => {
            for (position, author) in runs(authors.iter().rev().copied(), compat).enumerate() {
                *weights.entry(author).or_default() += (position + 1) as f64;
            }
        }
    }
    weights
}

/// The first author of every run of consecutive changes by the same author.
fn runs<'a>(
    authors: impl Iterator<Item = &'a str>,
    compat: &Compat,
) -> impl Iterator<Item = &'a str> {
    let mut previous = compat.drop_leading_empty_author.then_some("");
    authors.filter(move |&author| {
        let new_run = previous != Some(author);
        previous = Some(author);
        new_run
    })
}

/// Percentages rounded to 2 decimals, highest first, ties by name.
fn percentages<'a>(weights: &Weights<'a>, compat: &Compat) -> Vec<(&'a str, f64)> {
    let total: f64 = weights.values().sum();
    let mut shares: Vec<(&str, f64)> = weights
        .iter()
        .map(|(&author, &w)| (author, compat.round(w / total * 100.0)))
        .collect();
    shares.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    shares
}

/// The bus factor of one artifact: primary experts (at or above X), then
/// everyone at or above Y × the primary experts' mean percentage.
pub fn bus_factor<'a>(
    weights: &Weights<'a>,
    thresholds: &Thresholds,
    compat: &Compat,
) -> Vec<(&'a str, f64)> {
    if weights.is_empty() {
        return Vec::new();
    }
    let shares = percentages(weights, compat);
    let x = thresholds.primary.unwrap_or(1.0 / weights.len() as f64);
    let primary_threshold = compat.round(x * 100.0);
    let primary: Vec<f64> = shares
        .iter()
        .map(|s| s.1)
        .take_while(|&p| p >= primary_threshold)
        .collect();
    if primary.is_empty() {
        return Vec::new();
    }
    let mean = primary.iter().sum::<f64>() / primary.len() as f64;
    let threshold = compat.round(mean * thresholds.secondary);
    shares
        .into_iter()
        .take_while(|s| s.1 >= threshold)
        .collect()
}

fn experts(bus_factor: &[(&str, f64)]) -> Vec<Expert> {
    bus_factor
        .iter()
        .map(|&(author, knowledge)| Expert {
            author: author.to_owned(),
            knowledge,
        })
        .collect()
}

/// Adds a file's bus factor to an aggregate, creating it only for a
/// non-empty bus factor, as the old tool did.
fn accumulate<'a, K: std::hash::Hash + Eq>(
    groups: &mut IndexMap<K, Weights<'a>>,
    key: K,
    bus_factor: &[(&'a str, f64)],
) {
    if bus_factor.is_empty() {
        return;
    }
    let weights = groups.entry(key).or_default();
    for &(author, knowledge) in bus_factor {
        *weights.entry(author).or_default() += knowledge;
    }
}

fn groups<K: AsRef<str>>(
    groups: IndexMap<K, Weights<'_>>,
    thresholds: &Thresholds,
    compat: &Compat,
) -> Vec<Group> {
    groups
        .iter()
        .map(|(name, weights)| Group {
            name: name.as_ref().to_owned(),
            bus_factor: experts(&bus_factor(weights, thresholds, compat)),
        })
        .collect()
}

/// Computes every level the old tool reported.
pub fn compute(history: &History, params: &Params) -> Results {
    let Params {
        strategy,
        thresholds,
        compat,
    } = params;
    let reference = history.ref_name(history.reference);

    let mut files = Vec::with_capacity(history.files.len());
    let mut dirs: IndexMap<String, Weights> = IndexMap::new();
    let mut exts: IndexMap<String, Weights> = IndexMap::new();
    let mut refs: IndexMap<&str, Weights> = IndexMap::new();
    let mut relevance = Weights::new();
    let mut users: IndexSet<&str> = IndexSet::new();
    let mut ext_counts: IndexMap<String, usize> = IndexMap::new();

    let identities = compat.identities(history);
    for file in &history.files {
        let mut authors = Vec::new();
        for change in &file.changes {
            let [author, committer] = &identities[change.commit as usize];
            users.insert(&author.name);
            if compat.committers_are_users {
                users.insert(&committer.name);
            }
            let n = compat.multiplicity(change);
            authors.extend(std::iter::repeat_n(author.name.as_str(), n));
        }
        let ext = file.extension();
        let ext_key = ext.rsplit('.').next().unwrap_or(ext).to_lowercase();
        let counted = if compat.raw_extension_relevance {
            ext.to_owned()
        } else {
            ext_key.clone()
        };
        *ext_counts.entry(counted).or_default() += 1;

        let file_bus_factor =
            bus_factor(&knowledge(*strategy, &authors, compat), thresholds, compat);

        let mut file_dirs = file.dirs();
        if file_dirs.is_empty() {
            file_dirs.push(ROOT_DIR_FALLBACK.to_owned());
        }
        for dir in file_dirs {
            accumulate(&mut dirs, dir, &file_bus_factor);
        }
        accumulate(&mut exts, ext_key, &file_bus_factor);
        accumulate(&mut refs, reference, &file_bus_factor);
        for &(author, knowledge) in &file_bus_factor {
            *relevance.entry(author).or_default() += knowledge;
        }
        files.push(experts(&file_bus_factor));
    }

    Results {
        files,
        dirs: groups(dirs, thresholds, compat),
        exts: groups(exts, thresholds, compat),
        refs: groups(refs, thresholds, compat),
        users: user_shares(&relevance, &users, thresholds, compat),
        top_extensions: top_extensions(&ext_counts, history.files.len(), compat),
    }
}

fn user_shares(
    relevance: &Weights,
    users: &IndexSet<&str>,
    thresholds: &Thresholds,
    compat: &Compat,
) -> Vec<UserShare> {
    let in_bus_factor: IndexSet<&str> = bus_factor(relevance, thresholds, compat)
        .into_iter()
        .map(|(author, _)| author)
        .collect();
    let total: f64 = relevance.values().sum();
    let mut ranked: Vec<(&str, f64)> = relevance.iter().map(|(&a, &r)| (a, r)).collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let mut shares: Vec<UserShare> = ranked
        .into_iter()
        .map(|(name, r)| UserShare {
            name: name.to_owned(),
            knowledge: Some(compat.round(r / total * 100.0)),
            in_bus_factor: in_bus_factor.contains(name),
        })
        .collect();
    let mut idle: Vec<&str> = users
        .iter()
        .copied()
        .filter(|u| !relevance.contains_key(u))
        .collect();
    idle.sort_unstable();
    shares.extend(idle.into_iter().map(|name| UserShare {
        name: name.to_owned(),
        knowledge: None,
        in_bus_factor: false,
    }));
    shares
}

fn top_extensions(
    counts: &IndexMap<String, usize>,
    file_count: usize,
    compat: &Compat,
) -> Vec<ExtensionShare> {
    let mut ranked: Vec<(&str, usize)> = counts.iter().map(|(e, &n)| (e.as_str(), n)).collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    ranked
        .into_iter()
        .take(3)
        .map(|(name, n)| ExtensionShare {
            name: name.to_owned(),
            percentage: compat.round(n as f64 / file_count as f64 * 100.0),
        })
        .collect()
}

/// Python 2.7's `round(x, digits)`: the decimal nearest to the exact binary
/// value of `x`, ties away from zero, returned as the nearest `f64`.
///
/// Rust's formatting rounds the exact value too, but ties to even. An exact
/// tie at `digits` decimals means `x × 2 × 10^digits` is an odd integer, which
/// holds exactly when the lowest set bit of `x` is worth `2^-(digits + 1)`.
pub fn round_py27(x: f64, digits: u32) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    if lowest_bit_exponent(x) == -(digits as i32 + 1) {
        // x = k + 0.5 after scaling, and the product is exact.
        let scale = 10f64.powi(digits as i32);
        return (x * scale).round() / scale;
    }
    format!("{x:.prec$}", prec = digits as usize)
        .parse()
        .expect("formatted float parses")
}

/// `round(x, digits)` on the decimal people read: the shortest decimal that
/// converts back to `x`, rounded half away from zero, returned as the
/// nearest `f64`. 5.265 gives 5.27, where [`round_py27`] gives 5.26.
pub fn round_decimal(x: f64, digits: u32) -> f64 {
    if !x.is_finite() {
        return x;
    }
    // `Display` for f64 prints the shortest round-trip digits, never in
    // exponent notation.
    let shown = format!("{}", x.abs());
    let (int, frac) = shown.split_once('.').unwrap_or((&shown, ""));
    let digits = digits as usize;
    if frac.len() <= digits {
        return x;
    }
    let mut kept: Vec<u8> = int.bytes().chain(frac.bytes().take(digits)).collect();
    if frac.as_bytes()[digits] >= b'5' {
        // Carry through the kept digits.
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, b'1');
                break;
            }
            i -= 1;
            if kept[i] == b'9' {
                kept[i] = b'0';
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    let split = kept.len() - digits;
    let text = format!(
        "{}.{}",
        std::str::from_utf8(&kept[..split]).expect("ASCII digits"),
        std::str::from_utf8(&kept[split..]).expect("ASCII digits")
    );
    let rounded: f64 = text.parse().expect("digits parse");
    rounded.copysign(x)
}

/// `e` such that the lowest set bit of the finite, non-zero `x` is `2^e`.
fn lowest_bit_exponent(x: f64) -> i32 {
    let bits = x.to_bits();
    let biased = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1 << 52) - 1);
    let (mantissa, exponent) = if biased == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1 << 52), biased - 1075)
    };
    exponent + mantissa.trailing_zeros() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{Change, Commit, HistoryBuilder, Identity};

    #[test]
    fn rounding_matches_python_2_7() {
        // Exact ties go away from zero; Rust's formatting would give 0.12.
        assert_eq!(round_py27(0.125, 2), 0.13);
        assert_eq!(round_py27(-0.125, 2), -0.13);
        assert_eq!(round_py27(2.5, 0), 3.0);
        assert_eq!(round_py27(0.375, 2), 0.38);
        // Not ties: the binary value lies below the decimal midpoint.
        assert_eq!(round_py27(5.265, 2), 5.26);
        assert_eq!(round_py27(2.675, 2), 2.67);
        assert_eq!(round_py27(1.0 / 3.0 * 100.0, 2), 33.33);
        assert_eq!(round_py27(200.0 / 3.0, 2), 66.67);
        assert_eq!(round_py27(100.0, 2), 100.0);
    }

    #[test]
    fn decimal_rounding_uses_the_shown_digits() {
        assert_eq!(round_decimal(5.265, 2), 5.27);
        assert_eq!(round_decimal(2.675, 2), 2.68);
        assert_eq!(round_decimal(0.125, 2), 0.13);
        assert_eq!(round_decimal(-0.125, 2), -0.13);
        assert_eq!(round_decimal(99.995, 2), 100.0);
        assert_eq!(round_decimal(9.999, 2), 10.0);
        assert_eq!(round_decimal(1.0 / 3.0 * 100.0, 2), 33.33);
        assert_eq!(round_decimal(200.0 / 3.0, 2), 66.67);
        assert_eq!(round_decimal(12.0, 2), 12.0);
        assert_eq!(round_decimal(1e-9, 2), 0.0);
        assert_eq!(round_decimal(2.5, 0), 3.0);
        let fixed = Compat::FIXED;
        assert_eq!(fixed.round(5.265), 5.27);
        assert_eq!(Compat::LEGACY.round(5.265), 5.26);
    }

    const LEGACY: Compat = Compat::LEGACY;

    #[test]
    fn strategies_follow_the_old_examples() {
        // Newest first: D B B A B A (oldest A).
        let authors = ["D", "B", "B", "A", "B", "A"];
        let w = |s| knowledge(s, &authors, &LEGACY);
        assert_eq!(w(Strategy::LastChange), IndexMap::from([("D", 1.0)]));
        assert_eq!(
            w(Strategy::MultipleChanges),
            IndexMap::from([("D", 1.0), ("B", 3.0), ("A", 2.0)])
        );
        assert_eq!(
            w(Strategy::DistinctChanges),
            IndexMap::from([("D", 1.0), ("B", 2.0), ("A", 2.0)])
        );
        // The docstring's example: A x1, B x2, A x3, B x4, D x5.
        assert_eq!(
            w(Strategy::WeightedDistinctChanges),
            IndexMap::from([("A", 4.0), ("B", 6.0), ("D", 5.0)])
        );
    }

    #[test]
    fn leading_empty_author_is_a_legacy_quirk() {
        let fixed = Compat {
            drop_leading_empty_author: false,
            ..LEGACY
        };
        // Distinct changes walk newest first, weighted ones oldest first.
        for (strategy, authors) in [
            (Strategy::DistinctChanges, ["", "", "B"]),
            (Strategy::WeightedDistinctChanges, ["B", "", ""]),
        ] {
            assert_eq!(knowledge(strategy, &authors, &LEGACY).len(), 1);
            assert_eq!(knowledge(strategy, &authors, &fixed).len(), 2);
        }
        // Only the start counts: a later "" run is counted.
        let middle = ["", "A", "", "B", ""];
        assert_eq!(
            knowledge(Strategy::DistinctChanges, &middle, &LEGACY)[""],
            2.0
        );
    }

    fn weights<'a>(pairs: &[(&'a str, f64)]) -> Weights<'a> {
        pairs.iter().copied().collect()
    }

    #[test]
    fn bus_factor_uses_x_then_y() {
        let w = weights(&[("A", 6.0), ("B", 3.0), ("C", 1.0)]);
        // X = 1/3 → 33.33: only A (60) is primary; Y × 60 = 30 adds B.
        assert_eq!(
            bus_factor(&w, &Thresholds::default(), &LEGACY),
            [("A", 60.0), ("B", 30.0)]
        );
        let strict = Thresholds {
            primary: None,
            secondary: 1.0,
        };
        assert_eq!(bus_factor(&w, &strict, &LEGACY), [("A", 60.0)]);
        let low_x = Thresholds {
            primary: Some(0.1),
            secondary: 0.5,
        };
        // Primary A, B, C (mean 33.33) → threshold 16.67.
        assert_eq!(bus_factor(&w, &low_x, &LEGACY), [("A", 60.0), ("B", 30.0)]);
    }

    #[test]
    fn unreachable_x_gives_an_empty_bus_factor() {
        let w = weights(&[("A", 1.0), ("B", 1.0)]);
        let t = Thresholds {
            primary: Some(0.9),
            secondary: 0.5,
        };
        assert!(bus_factor(&w, &t, &LEGACY).is_empty());
        assert!(bus_factor(&Weights::new(), &Thresholds::default(), &LEGACY).is_empty());
    }

    #[test]
    fn ties_are_ordered_by_name() {
        let w = weights(&[("B", 1.0), ("A", 1.0)]);
        assert_eq!(
            bus_factor(&w, &Thresholds::default(), &LEGACY),
            [("A", 50.0), ("B", 50.0)]
        );
    }

    fn person(name: &str) -> Identity {
        Identity {
            name: name.into(),
            email: format!("{name}@example.org"),
        }
    }

    /// Files: `src/a.rs` by alice (refs main+dev) then bob, `README` by bob
    /// and committed by carol.
    fn sample() -> History {
        let mut b = HistoryBuilder::new("demo", "main");
        let dev = b.ref_id("dev");
        let mut commit = |sha: &str, author: &str, committer: &str| {
            b.commit_id(Commit {
                sha: sha.into(),
                author: person(author),
                committer: person(committer),
                authored_date: "2020-01-01 00:00:00".into(),
                committed_date: "2020-01-01 00:00:00".into(),
            })
            .unwrap()
        };
        let c1 = commit("1", "alice", "alice");
        let c2 = commit("2", "bob", "bob");
        let c3 = commit("3", "bob", "carol");
        b.add_file(
            "src/a.rs",
            vec![
                Change {
                    commit: c2,
                    refs: vec![0],
                },
                Change {
                    commit: c1,
                    refs: vec![0, dev],
                },
            ],
        );
        b.add_file(
            "README",
            vec![Change {
                commit: c3,
                refs: vec![0],
            }],
        );
        b.build()
    }

    #[test]
    fn duplicates_per_ref_inflate_multiple_changes() {
        let h = sample();
        let mut params = Params {
            strategy: Strategy::MultipleChanges,
            ..Params::default()
        };
        let legacy = compute(&h, &params);
        // alice counts twice (main and dev): 66.67 vs 33.33.
        assert_eq!(legacy.files[0][0].author, "alice");
        assert_eq!(legacy.files[0][0].knowledge, 66.67);
        params.compat.duplicate_changes_per_ref = false;
        let once = compute(&h, &params);
        assert_eq!(once.files[0][0].knowledge, 50.0);
    }

    #[test]
    fn aggregates_every_level() {
        let h = sample();
        let r = compute(&h, &Params::default());
        let names = |g: &[Group]| g.iter().map(|g| g.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&r.dirs), ["src/", "/"]);
        assert_eq!(names(&r.exts), ["rs", ""]);
        assert_eq!(names(&r.refs), ["main"]);
        // Last change: bob owns both files.
        assert_eq!(r.users[0].name, "bob");
        assert_eq!(r.users[0].knowledge, Some(100.0));
        assert!(r.users[0].in_bus_factor);
        // alice authored, carol only committed: both listed without knowledge.
        let idle: Vec<_> = r.users[1..]
            .iter()
            .map(|u| (u.name.as_str(), u.knowledge))
            .collect();
        assert_eq!(idle, [("alice", None), ("carol", None)]);
        assert_eq!(r.top_extensions.len(), 2);
        assert_eq!(r.top_extensions[0].percentage, 50.0);

        let mut params = Params::default();
        params.compat.committers_are_users = false;
        assert_eq!(compute(&h, &params).users.len(), 2);
    }

    #[test]
    fn extension_relevance_lowercases_only_in_fixed_mode() {
        let mut b = HistoryBuilder::new("demo", "main");
        let c = b
            .commit_id(Commit {
                sha: "1".into(),
                author: person("a"),
                committer: person("a"),
                authored_date: String::new(),
                committed_date: String::new(),
            })
            .unwrap();
        for path in ["x.PY", "y.py"] {
            b.add_file(
                path,
                vec![Change {
                    commit: c,
                    refs: vec![0],
                }],
            );
        }
        let h = b.build();
        let mut params = Params::default();
        assert_eq!(compute(&h, &params).exts.len(), 1);
        // extension_relevance keeps the raw extension in legacy mode.
        assert_eq!(compute(&h, &params).top_extensions.len(), 2);
        params.compat.raw_extension_relevance = false;
        assert_eq!(compute(&h, &params).exts.len(), 1);
        assert_eq!(compute(&h, &params).top_extensions.len(), 1);
    }
}
