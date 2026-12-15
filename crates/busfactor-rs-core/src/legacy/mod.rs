//! Gitana `repo_data.json` → `History`, and the old output JSON files.
//!
//! Gitana's export has one JSON object per line and file. Its change list
//! repeats each change once per ref that contains the commit, adjacently;
//! the reader stores each change once with those refs, and
//! `Compat::duplicate_changes_per_ref` expands them again.

mod resolve;

use std::io::Write;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize, Serializer};

pub use resolve::{ExportStop, PROJECT, resolve, resolve_with_stop};

use crate::compat::Compat;
use crate::history::{Change, Commit, File, History, HistoryBuilder, Identity, RefId};
use crate::metric::{Expert, Group, Results};

#[derive(Debug, thiserror::Error)]
pub enum LegacyError {
    #[error("line {line}: {source}")]
    Json {
        line: usize,
        source: serde_json::Error,
    },
    #[error("line {line}: {message}")]
    Unsupported { line: usize, message: String },
    #[error("no file entries")]
    Empty,
}

#[derive(Deserialize)]
struct Entry {
    repo: String,
    #[serde(rename = "ref")]
    reference: String,
    name: String,
    ext: String,
    dirs: Vec<String>,
    file_changes: Vec<FileChange>,
    commits: Vec<CommitRef>,
}

#[derive(Deserialize)]
struct FileChange {
    author: Person,
    committer: Person,
    /// Gitana's exporter shifts its columns: `additions` holds the sha.
    #[serde(rename = "additions")]
    sha: String,
    authored_date: String,
    committed_date: String,
}

#[derive(Deserialize)]
struct Person {
    name: String,
    email: String,
}

#[derive(Deserialize)]
struct CommitRef {
    sha: String,
    #[serde(rename = "ref")]
    reference: String,
}

impl From<Person> for Identity {
    fn from(p: Person) -> Self {
        Identity {
            name: p.name,
            email: p.email,
        }
    }
}

/// Reads Gitana's `repo_data.json`, exported for one reference.
pub fn read_repo_data(text: &str) -> Result<History, LegacyError> {
    let mut builder: Option<(HistoryBuilder, String, String)> = None;
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        if raw.trim().is_empty() {
            continue;
        }
        let unsupported = |message: String| LegacyError::Unsupported { line, message };
        let entry: Entry =
            serde_json::from_str(raw).map_err(|source| LegacyError::Json { line, source })?;
        let (b, repo, reference) = builder.get_or_insert_with(|| {
            (
                HistoryBuilder::new(&entry.repo, &entry.reference),
                entry.repo.clone(),
                entry.reference.clone(),
            )
        });
        if entry.repo != *repo || entry.reference != *reference {
            return Err(unsupported(format!(
                "entry for {}@{} in an export of {repo}@{reference}; only single-reference exports are supported",
                entry.repo, entry.reference
            )));
        }

        let path = match entry.dirs.as_slice() {
            [root] if root == "/" => entry.name.clone(),
            [innermost, ..] => format!("{innermost}{}", entry.name),
            [] => return Err(unsupported("file without dirs".into())),
        };
        let mut file = File {
            path,
            changes: Vec::new(),
        };
        if file.dirs() != entry.dirs || file.extension() != entry.ext {
            return Err(unsupported(format!(
                "dirs {:?} and ext {:?} of {} do not follow from its path",
                entry.dirs, entry.ext, file.path
            )));
        }

        let mut refs_of: IndexMap<&str, Vec<RefId>> = IndexMap::new();
        for c in &entry.commits {
            let id = b.ref_id(&c.reference);
            let refs = refs_of.entry(c.sha.as_str()).or_default();
            if !refs.contains(&id) {
                refs.push(id);
            }
        }

        let mut changes = entry.file_changes.into_iter().peekable();
        while let Some(change) = changes.next() {
            let mut copies = 1;
            while changes.next_if(|next| next.sha == change.sha).is_some() {
                copies += 1;
            }
            let refs = refs_of
                .get(change.sha.as_str())
                .cloned()
                .unwrap_or_default();
            if refs.len() != copies {
                return Err(unsupported(format!(
                    "{}: change {} appears {copies} times in a row but its commit is in {} refs",
                    file.path,
                    change.sha,
                    refs.len()
                )));
            }
            let commit = b
                .commit_id(Commit {
                    sha: change.sha,
                    author: change.author.into(),
                    committer: change.committer.into(),
                    authored_date: change.authored_date,
                    committed_date: change.committed_date,
                })
                .map_err(|e| unsupported(e.to_string()))?;
            file.changes.push(Change { commit, refs });
        }
        b.add_file(file.path, file.changes);
    }
    builder.map(|(b, ..)| b.build()).ok_or(LegacyError::Empty)
}

/// The names of the old tool's output files, in the order
/// [`output_files`] returns them. The old tool's own runs lack
/// `.references.json`.
pub const OUTPUT_FILES: [&str; 7] = [
    ".references.json",
    "dirs.json",
    "files.json",
    "exts.json",
    "user_relevance.json",
    "extension_relevance.json",
    "project_info.json",
];

/// The old tool's output files, by name, as `simplejson` wrote them
/// (`", "`/`": "` separators, ASCII only, Python float repr).
pub fn output_files(history: &History, results: &Results) -> Vec<(&'static str, String)> {
    let reference = history.ref_name(history.reference);
    let files: Vec<FileOut> = history
        .files
        .iter()
        .zip(&results.files)
        .map(|(file, bus_factor)| FileOut {
            dirs: file.dirs(),
            ext: file.extension(),
            name: file.name(),
            kind: "file",
            reference,
            bus_factor: experts(bus_factor),
        })
        .collect();
    let users: Vec<UserOut> = results
        .users
        .iter()
        .map(|u| UserOut {
            name: &u.name,
            knowledge: Knowledge(u.knowledge),
            kind: "user",
            status: if u.in_bus_factor {
                "in bus factor"
            } else {
                "not in bus factor"
            },
        })
        .collect();
    let extensions: Vec<ExtensionOut> = results
        .top_extensions
        .iter()
        .map(|e| ExtensionOut {
            name: &e.name,
            percentage: e.percentage,
        })
        .collect();

    let contents = [
        dump("references", &groups(&results.refs, "ref", None)),
        dump("dirs", &groups(&results.dirs, "dir", Some(reference))),
        dump("files", &files),
        dump("exts", &groups(&results.exts, "ext", None)),
        dump("user_relevance", &users),
        dump("extension_relevance", &extensions),
        dump(
            "project_info",
            &ProjectOut {
                name: &history.project,
            },
        ),
    ];
    OUTPUT_FILES.into_iter().zip(contents).collect()
}

fn groups<'a>(
    groups: &'a [Group],
    kind: &'static str,
    reference: Option<&'a str>,
) -> Vec<GroupOut<'a>> {
    groups
        .iter()
        .map(|g| GroupOut {
            name: &g.name,
            kind,
            reference,
            bus_factor: experts(&g.bus_factor),
        })
        .collect()
}

#[derive(Serialize)]
struct ExpertOut<'a> {
    author: &'a str,
    knowledge: f64,
}

fn experts(bus_factor: &[Expert]) -> Vec<ExpertOut<'_>> {
    bus_factor
        .iter()
        .map(|e| ExpertOut {
            author: &e.author,
            knowledge: e.knowledge,
        })
        .collect()
}

#[derive(Serialize)]
struct FileOut<'a> {
    dirs: Vec<String>,
    ext: &'a str,
    name: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(rename = "ref")]
    reference: &'a str,
    bus_factor: Vec<ExpertOut<'a>>,
}

#[derive(Serialize)]
struct GroupOut<'a> {
    name: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    reference: Option<&'a str>,
    bus_factor: Vec<ExpertOut<'a>>,
}

#[derive(Serialize)]
struct UserOut<'a> {
    name: &'a str,
    knowledge: Knowledge,
    #[serde(rename = "type")]
    kind: &'static str,
    status: &'static str,
}

/// A user's percentage; the old tool wrote the integer `0` for users in no
/// bus factor.
struct Knowledge(Option<f64>);

impl Serialize for Knowledge {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Some(k) => s.serialize_f64(k),
            None => s.serialize_u8(0),
        }
    }
}

#[derive(Serialize)]
struct ExtensionOut<'a> {
    name: &'a str,
    percentage: f64,
}

#[derive(Serialize)]
struct ProjectOut<'a> {
    name: &'a str,
}

/// `json.dumps({key: value}) + "\n"` in Python 2.7 `simplejson`.
fn dump<T: Serialize + ?Sized>(key: &str, value: &T) -> String {
    let wrapped: IndexMap<&str, &T> = IndexMap::from([(key, value)]);
    let mut out = simplejson(&wrapped);
    out.push('\n');
    out
}

/// `json.dumps(value)` in Python 2.7 `simplejson`.
fn simplejson<T: Serialize + ?Sized>(value: &T) -> String {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, SimpleJson);
    value
        .serialize(&mut ser)
        .expect("serializing to memory cannot fail");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

/// Gitana's `repo_data.json` for a history: one line per file with the
/// fields [`read_repo_data`] reads, in Gitana's layout (each change once per
/// ref, the sha in `additions`). Identities are resolved as `compat` says,
/// as Gitana exported them.
pub fn write_repo_data(history: &History, compat: &Compat) -> String {
    let identities = compat.identities(history);
    let reference = history.ref_name(history.reference);
    let mut out = String::new();
    for (index, file) in history.files.iter().enumerate() {
        let mut commits = Vec::new();
        let mut file_changes = Vec::new();
        for change in &file.changes {
            let commit = history.commit(change.commit);
            let [author, committer] = &identities[change.commit as usize];
            for &r in &change.refs {
                commits.push(CommitRefOut {
                    sha: &commit.sha,
                    reference: history.ref_name(r),
                });
                file_changes.push(FileChangeOut {
                    author: PersonOut::from(author.as_ref()),
                    committer: PersonOut::from(committer.as_ref()),
                    authored_date: &commit.authored_date,
                    committed_date: &commit.committed_date,
                    additions: &commit.sha,
                });
            }
        }
        let entry = EntryOut {
            repo: &history.project,
            reference,
            id: (index + 1).to_string(),
            name: file.name(),
            ext: file.extension(),
            dirs: file.dirs(),
            commits,
            file_changes,
        };
        out.push_str(&simplejson(&entry));
        out.push('\n');
    }
    out
}

#[derive(Serialize)]
struct EntryOut<'a> {
    repo: &'a str,
    #[serde(rename = "ref")]
    reference: &'a str,
    id: String,
    name: &'a str,
    ext: &'a str,
    dirs: Vec<String>,
    commits: Vec<CommitRefOut<'a>>,
    file_changes: Vec<FileChangeOut<'a>>,
}

#[derive(Serialize)]
struct CommitRefOut<'a> {
    sha: &'a str,
    #[serde(rename = "ref")]
    reference: &'a str,
}

#[derive(Serialize)]
struct FileChangeOut<'a> {
    author: PersonOut<'a>,
    committer: PersonOut<'a>,
    authored_date: &'a str,
    committed_date: &'a str,
    /// Gitana's shifted column: the sha.
    additions: &'a str,
}

#[derive(Serialize)]
struct PersonOut<'a> {
    name: &'a str,
    email: &'a str,
}

impl<'a> From<&'a Identity> for PersonOut<'a> {
    fn from(who: &'a Identity) -> Self {
        PersonOut {
            name: &who.name,
            email: &who.email,
        }
    }
}

struct SimpleJson;

impl serde_json::ser::Formatter for SimpleJson {
    fn begin_array_value<W: ?Sized + Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        if first { Ok(()) } else { w.write_all(b", ") }
    }

    fn begin_object_key<W: ?Sized + Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        if first { Ok(()) } else { w.write_all(b", ") }
    }

    fn begin_object_value<W: ?Sized + Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        w.write_all(b": ")
    }

    fn write_f64<W: ?Sized + Write>(&mut self, w: &mut W, value: f64) -> std::io::Result<()> {
        w.write_all(python_repr(value).as_bytes())
    }

    /// `ensure_ascii`: everything outside printable ASCII as `\uXXXX`.
    fn write_string_fragment<W: ?Sized + Write>(
        &mut self,
        w: &mut W,
        fragment: &str,
    ) -> std::io::Result<()> {
        for c in fragment.chars() {
            if (' '..='~').contains(&c) {
                write!(w, "{c}")?;
            } else {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    write!(w, "\\u{unit:04x}")?;
                }
            }
        }
        Ok(())
    }
}

/// Python 2.7 `repr(float)`: shortest round-trip digits, exponent form below
/// 1e-4 and from 1e16 on.
fn python_repr(x: f64) -> String {
    let sci = format!("{x:e}");
    let (mantissa, exp) = sci.split_once('e').expect("{:e} has an exponent");
    let exp: i32 = exp.parse().expect("{:e} exponent is an integer");
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|&c| c != '.').collect();
    if !(-4..16).contains(&exp) {
        let (first, rest) = digits.split_at(1);
        let dot = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let esign = if exp < 0 { '-' } else { '+' };
        return format!("{sign}{first}{dot}e{esign}{:02}", exp.abs());
    }
    let point = exp + 1;
    if point <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat((-point) as usize))
    } else if point as usize >= digits.len() {
        format!(
            "{sign}{digits}{}.0",
            "0".repeat(point as usize - digits.len())
        )
    } else {
        let (int, frac) = digits.split_at(point as usize);
        format!("{sign}{int}.{frac}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metric::{Params, compute};

    #[test]
    fn floats_print_like_python() {
        for (x, s) in [
            (100.0, "100.0"),
            (88.24, "88.24"),
            (0.0, "0.0"),
            (0.01, "0.01"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.5e-7, "1.5e-07"),
            (1e16, "1e+16"),
            (1234567890123456.0, "1234567890123456.0"),
            (-2.5, "-2.5"),
        ] {
            assert_eq!(python_repr(x), s);
        }
    }

    #[test]
    fn strings_are_ascii_escaped() {
        assert_eq!(
            dump("n", "Jürgen \u{1F600}\u{7f}\n"),
            "{\"n\": \"J\\u00fcrgen \\ud83d\\ude00\\u007f\\n\"}\n"
        );
    }

    const LINE: &str = r#"{"repo": "target_repo", "ref": "origin/main", "name": "a.py", "ext": "py", "dirs": ["src/"], "id": "7",
        "commits": [{"sha": "s2", "ref": "origin/main"}, {"sha": "s1", "ref": "origin/main"}, {"sha": "s1", "ref": "v1"}],
        "file_changes": [
          {"author": {"name": "bob", "email": "b@x"}, "committer": {"name": "bob", "email": "b@x"}, "additions": "s2", "deletions": "1", "sha": "0", "authored_date": "2020-01-02 00:00:00", "committed_date": "2020-01-02 00:00:00", "patch": {}},
          {"author": {"name": "Ann", "email": "a@x"}, "committer": {"name": "GitHub", "email": "g@x"}, "additions": "s1", "deletions": "1", "sha": "0", "authored_date": "2020-01-01 00:00:00", "committed_date": "2020-01-01 00:00:00", "patch": {}},
          {"author": {"name": "Ann", "email": "a@x"}, "committer": {"name": "GitHub", "email": "g@x"}, "additions": "s1", "deletions": "1", "sha": "0", "authored_date": "2020-01-01 00:00:00", "committed_date": "2020-01-01 00:00:00", "patch": {}}
        ]}"#;

    #[test]
    fn reads_gitana_export_and_collapses_duplicates() {
        let text = LINE.replace('\n', " ");
        let h = read_repo_data(&text).unwrap();
        assert_eq!(h.project, "target_repo");
        assert_eq!(h.refs, ["origin/main", "v1"]);
        assert_eq!(h.files[0].path, "src/a.py");
        let refs: Vec<_> = h.files[0].changes.iter().map(|c| c.refs.clone()).collect();
        assert_eq!(refs, [vec![0], vec![0, 1]]);
        assert_eq!(h.commits[1].committer.name, "GitHub");

        let out = output_files(&h, &compute(&h, &Params::default()));
        let get = |name| &out.iter().find(|(n, _)| *n == name).unwrap().1;
        assert_eq!(
            get("files.json"),
            "{\"files\": [{\"dirs\": [\"src/\"], \"ext\": \"py\", \"name\": \"a.py\", \"type\": \"file\", \"ref\": \"origin/main\", \"bus_factor\": [{\"author\": \"bob\", \"knowledge\": 100.0}]}]}\n"
        );
        assert!(get("user_relevance.json").contains("{\"name\": \"GitHub\", \"knowledge\": 0, "));
        assert!(get("dirs.json").contains("\"ref\": \"origin/main\""));
        assert!(!get("exts.json").contains("\"ref\""));
    }

    #[test]
    fn written_repo_data_reads_back_to_the_same_results() {
        let text = LINE.replace('\n', " ");
        let h = read_repo_data(&text).unwrap();
        let again = read_repo_data(&write_repo_data(&h, &Compat::LEGACY)).unwrap();
        assert_eq!(again.files, h.files);
        let params = Params::default();
        assert_eq!(compute(&again, &params), compute(&h, &params));
    }

    #[test]
    fn rejects_duplicate_counts_that_do_not_match_refs() {
        let text = LINE
            .replace('\n', " ")
            .replace(r#", {"sha": "s1", "ref": "v1"}"#, "");
        assert!(matches!(
            read_repo_data(&text),
            Err(LegacyError::Unsupported { line: 1, .. })
        ));
    }
}
