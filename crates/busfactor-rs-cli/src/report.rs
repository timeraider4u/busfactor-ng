//! The HTML report: one self-contained file with the old JSON output, the
//! view modules and the CSS embedded (D14), drawn with plain SVG (D15).
//!
//! The views in `ui/js` are ES modules, so the v2 browser UI can import them
//! as they are. A page opened via `file://` cannot load module files, so here
//! they are inlined into one module script: `import` lines are dropped and
//! `export ` prefixes removed, which needs every module to follow two rules,
//! checked by the tests below: imports are single lines naming earlier
//! modules, and only declarations are exported.
//!
//! `serve` renders the same template as a live page, which loads the modules
//! as files instead (see `serve.rs`).

use anyhow::{Context, Result};
use busfactor_rs_core::compat::Compat;
use busfactor_rs_core::metric::Params;
use minijinja::{Environment, Value, context};
use serde_json::json;

const TEMPLATE: &str = include_str!("../ui/report.html");
const STYLE: &str = include_str!("../ui/style.css");

/// The view modules, each after the modules it imports; `main.js` is the
/// entry.
pub const MODULES: [(&str, &str); 7] = [
    ("model.js", include_str!("../ui/js/model.js")),
    ("summary.js", include_str!("../ui/js/summary.js")),
    ("users.js", include_str!("../ui/js/users.js")),
    ("grid.js", include_str!("../ui/js/grid.js")),
    ("details.js", include_str!("../ui/js/details.js")),
    ("report.js", include_str!("../ui/js/report.js")),
    ("main.js", include_str!("../ui/js/main.js")),
];

/// The report's file name in an output directory.
pub const FILE_NAME: &str = "report.html";

/// The report for the old tool's output files, given as (file name, JSON
/// text) pairs. `params` are shown when known; output from the old tool
/// does not record them.
pub fn render(project: &str, outputs: &[(&str, &str)], params: Option<&Params>) -> Result<String> {
    // The JSON texts go in as they are, so the page shows exactly the
    // numbers in the files.
    let mut data = String::from("{\"outputs\": {");
    for (i, (name, text)) in outputs.iter().enumerate() {
        serde_json::from_str::<serde_json::Value>(text)
            .with_context(|| format!("{name} is not valid JSON"))?;
        if i > 0 {
            data.push_str(", ");
        }
        data.push_str(&serde_json::to_string(name)?);
        data.push_str(": ");
        data.push_str(text.trim_end());
    }
    data.push_str("}, \"settings\": ");
    data.push_str(&settings(params).to_string());
    data.push('}');

    page(project, &data, false)
}

/// The page of `serve`: the controls instead of the settings line, and
/// `js/serve.js` as its script. `data` holds the initial settings, the
/// names of the modes and metrics and the path of the first history, if
/// any; the page names the project once it has read a history.
pub fn render_live(data: &serde_json::Value) -> Result<String> {
    page("a repository", &data.to_string(), true)
}

fn page(project: &str, data: &str, live: bool) -> Result<String> {
    let mut env = Environment::new();
    env.add_template("report.html", TEMPLATE)?;
    let script = if live {
        String::new()
    } else {
        inline_modules()
    };
    let page = env.get_template("report.html")?.render(context! {
        project,
        live,
        version => env!("CARGO_PKG_VERSION"),
        style => Value::from_safe_string(STYLE.to_owned()),
        script => Value::from_safe_string(script),
        data => Value::from_safe_string(script_safe(data)),
    })?;
    Ok(page)
}

/// The settings as the page shows them.
pub fn settings(params: Option<&Params>) -> serde_json::Value {
    match params {
        Some(p) => json!({
            "mode": match p.compat {
                Compat::LEGACY => "legacy",
                Compat::FIXED => "fixed",
                _ => "custom",
            },
            "metric": p.strategy.name(),
            "x": p.thresholds.primary,
            "y": p.thresholds.secondary,
        }),
        None => serde_json::Value::Null,
    }
}

/// JSON that cannot end its `<script>` element: `<` only occurs inside
/// strings, where `<` means the same.
fn script_safe(json: &str) -> String {
    json.replace('<', "\\u003c")
}

/// All modules as one module script.
fn inline_modules() -> String {
    let mut out = String::new();
    for (name, source) in MODULES {
        out.push_str("// ");
        out.push_str(name);
        out.push('\n');
        for line in source.lines() {
            if line.starts_with("import ") {
                continue;
            }
            out.push_str(line.strip_prefix("export ").unwrap_or(line));
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn modules_import_only_earlier_modules() {
        let mut seen = HashSet::new();
        for (name, source) in MODULES {
            for line in source.lines().filter(|l| l.starts_with("import ")) {
                let target = line
                    .split("from \"./")
                    .nth(1)
                    .and_then(|rest| rest.strip_suffix("\";"))
                    .unwrap_or_else(|| panic!("{name}: unsupported import: {line}"));
                assert!(seen.contains(target), "{name} imports {target} before it");
            }
            assert!(!source.contains("import("), "{name}: dynamic import");
            seen.insert(name);
        }
    }

    #[test]
    fn modules_export_only_declarations() {
        for (name, source) in MODULES {
            for line in source.lines().filter(|l| l.starts_with("export ")) {
                let declares = ["export function ", "export const ", "export class "]
                    .iter()
                    .any(|p| line.starts_with(p));
                assert!(declares, "{name}: unsupported export: {line}");
            }
            assert!(!source.contains(" export "), "{name}: indented export");
        }
    }

    #[test]
    fn top_level_names_are_unique_across_modules() {
        let mut names = HashSet::new();
        for (name, source) in MODULES {
            for line in source.lines() {
                let line = line.strip_prefix("export ").unwrap_or(line);
                let Some(rest) = ["function ", "const ", "let ", "class "]
                    .iter()
                    .find_map(|p| line.strip_prefix(p))
                else {
                    continue;
                };
                let ident: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
                    .collect();
                assert!(
                    names.insert(ident.clone()),
                    "{name}: {ident} is declared twice"
                );
            }
        }
    }

    #[test]
    fn embedded_sources_cannot_end_their_element() {
        for (name, source) in MODULES.iter().chain([&("style.css", STYLE)]) {
            let lower = source.to_ascii_lowercase();
            for bad in ["</script", "</style", "<!--"] {
                assert!(!lower.contains(bad), "{name} contains {bad}");
            }
        }
        assert_eq!(
            script_safe(r#"{"a": "</script>"}"#),
            r#"{"a": "\u003c/script>"}"#
        );
    }
}
