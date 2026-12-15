//! A history file read once, each mode's history resolved on first use: what
//! `compute --history`, `analyze` and the page of `serve` compute from.

use std::sync::OnceLock;

use crate::compat::Mode;
use crate::history::{History, RawHistory};
use crate::legacy::{self, ExportStop};
use crate::metric::{self, Params, Strategy, Thresholds};

/// A raw history and its resolved histories, one per [`Mode`], made when
/// first asked for. Shareable between threads.
pub struct Analysis {
    raw: RawHistory,
    resolved: [OnceLock<(History, Option<ExportStop>)>; Mode::ALL.len()],
}

impl Analysis {
    pub fn new(raw: RawHistory) -> Self {
        Analysis {
            raw,
            resolved: Default::default(),
        }
    }

    pub fn raw(&self) -> &RawHistory {
        &self.raw
    }

    /// The project name shown in reports.
    pub fn project(&self) -> &str {
        &self.raw.project
    }

    /// The analyzed ref.
    pub fn reference(&self) -> &str {
        self.raw.ref_name(self.raw.reference)
    }

    /// The history `mode` computes from and, in legacy mode, where Gitana's
    /// export would have stopped.
    pub fn history(&self, mode: Mode) -> (&History, Option<&ExportStop>) {
        let index = Mode::ALL
            .iter()
            .position(|m| *m == mode)
            .expect("every mode is in Mode::ALL");
        let (history, stop) = self.resolved[index].get_or_init(|| mode.resolve(&self.raw));
        (history, stop.as_ref())
    }

    /// The old tool's output files, as (file name, JSON text) pairs.
    pub fn compute(
        &self,
        mode: Mode,
        strategy: Strategy,
        thresholds: Thresholds,
    ) -> Vec<(&'static str, String)> {
        outputs(self.history(mode).0, &mode.params(strategy, thresholds))
    }
}

/// The old tool's output files for `history`, as (file name, JSON text)
/// pairs.
pub fn outputs(history: &History, params: &Params) -> Vec<(&'static str, String)> {
    legacy::output_files(history, &metric::compute(history, params))
}
