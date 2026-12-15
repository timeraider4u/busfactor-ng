//! WebAssembly bindings of `busfactor-rs-core` (v2): the browser loads a
//! history file once and recomputes the bus factor whenever the mode, the
//! metric, X or Y change.
//!
//! Built with `scripts/build-wasm.sh` into an ES module for `--target web`,
//! no bundler. From JavaScript:
//!
//! ```js
//! import init, { Analysis } from "./busfactor_rs_wasm.js";
//! await init();
//! const analysis = new Analysis(historyJson);   // gunzipped history file
//! const { files, stop } = JSON.parse(analysis.compute("fixed", "last_change", undefined, 0.5));
//! ```

use std::collections::BTreeMap;

use busfactor_rs_core::compat::Mode;
use busfactor_rs_core::history::{History, RawHistory};
use busfactor_rs_core::legacy::{self, ExportStop};
use busfactor_rs_core::metric::{self, Params, Strategy, Thresholds};
use wasm_bindgen::prelude::*;

/// A history file, read once, with each mode's history resolved on first use.
#[wasm_bindgen]
pub struct Analysis {
    raw: RawHistory,
    resolved: BTreeMap<&'static str, (History, Option<ExportStop>)>,
}

#[wasm_bindgen]
impl Analysis {
    /// Reads the JSON text of a history file (`export --history`, after
    /// gunzip).
    #[wasm_bindgen(constructor)]
    pub fn new(history_json: &str) -> Result<Analysis, JsError> {
        Ok(Analysis {
            raw: RawHistory::from_file_json(history_json)?,
            resolved: BTreeMap::new(),
        })
    }

    /// The project name shown in reports.
    #[wasm_bindgen(getter)]
    pub fn project(&self) -> String {
        self.raw.project.clone()
    }

    /// The analyzed ref.
    #[wasm_bindgen(getter)]
    pub fn reference(&self) -> String {
        self.raw.ref_name(self.raw.reference).to_owned()
    }

    /// The bus factor as the CLI computes it, as JSON:
    /// `{"files": {"files.json": "<text>", …}, "stop": null}`. `files` holds
    /// the old tool's output files with the same text the CLI writes;
    /// `stop` is `{"file", "commit"}` where Gitana's export would have
    /// stopped (legacy mode only).
    ///
    /// `mode`: `legacy` or `fixed`. `metric`: the old tool's strategy names
    /// (`last_change`, …). `x`: undefined for 1/D.
    pub fn compute(
        &mut self,
        mode: &str,
        metric: &str,
        x: Option<f64>,
        y: f64,
    ) -> Result<String, JsError> {
        let mode = Mode::from_name(mode).ok_or_else(|| JsError::new("unknown mode"))?;
        let strategy = Strategy::from_name(metric).ok_or_else(|| JsError::new("unknown metric"))?;
        for share in x.into_iter().chain([y]) {
            if !(0.0..=1.0).contains(&share) {
                return Err(JsError::new("X and Y must be between 0 and 1"));
            }
        }
        let raw = &self.raw;
        let (history, stop) = self
            .resolved
            .entry(mode.name())
            .or_insert_with(|| mode.resolve(raw));
        let params = Params {
            strategy,
            thresholds: Thresholds {
                primary: x,
                secondary: y,
            },
            compat: mode.compat(),
        };
        Ok(outputs(history, &params, stop.as_ref()))
    }
}

/// The JSON that [`Analysis::compute`] returns; public so that natively
/// built code can check the browser's results against its own.
pub fn outputs(history: &History, params: &Params, stop: Option<&ExportStop>) -> String {
    let results = metric::compute(history, params);
    let files: serde_json::Map<String, serde_json::Value> = legacy::output_files(history, &results)
        .into_iter()
        .map(|(name, text)| (name.to_owned(), text.into()))
        .collect();
    let stop = stop.map(|s| serde_json::json!({"file": s.file, "commit": s.commit}));
    serde_json::json!({"files": files, "stop": stop}).to_string()
}
