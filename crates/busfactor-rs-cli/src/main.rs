//! `busfactor-rs` command-line tool. `analyze` and `report` arrive with M3–M4.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use busfactor_rs_core::compat::Compat;
use busfactor_rs_core::legacy;
use busfactor_rs_core::metric::{self, Params, Strategy, Thresholds};
use clap::{Parser, Subcommand, ValueEnum};

/// Bus factor analysis of git repositories.
#[derive(Debug, Parser)]
#[command(name = "busfactor-rs", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Compute the bus factor from an existing history and write the old
    /// tool's JSON files.
    Compute(ComputeArgs),
    /// Read a local git repository and write its history as Gitana's
    /// repo_data.json, for checking against the old tool.
    Export(ExportArgs),
}

#[derive(Debug, clap::Args)]
struct ExportArgs {
    /// Path of the git repository.
    repo: PathBuf,
    /// Ref to analyze, e.g. origin/main or a tag [default: origin/HEAD's
    /// target].
    #[arg(long = "ref", value_name = "REF")]
    reference: Option<String>,
    /// Where to write repo_data.json.
    #[arg(long, value_name = "FILE")]
    legacy_json: PathBuf,
}

#[derive(Debug, clap::Args)]
struct ComputeArgs {
    /// Gitana's repo_data.json, as exported for the old busfactor tool.
    #[arg(long, value_name = "FILE")]
    legacy_json: PathBuf,
    /// How changes turn into knowledge.
    #[arg(long, value_enum, default_value_t = MetricArg::LastChange)]
    metric: MetricArg,
    /// X: share (0–1) an author needs to be a primary expert [default: 1/D,
    /// with D the number of authors of the artifact].
    #[arg(short = 'x', long, value_name = "X", value_parser = share)]
    primary: Option<f64>,
    /// Y: share (0–1) of the primary experts' mean an author needs to be in
    /// the bus factor.
    #[arg(short = 'y', long, value_name = "Y", default_value_t = 0.5, value_parser = share)]
    secondary: f64,
    /// Directory for the JSON files; created if missing.
    #[arg(short, long, value_name = "DIR")]
    output: PathBuf,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum MetricArg {
    LastChange,
    MultipleChanges,
    DistinctChanges,
    WeightedDistinctChanges,
}

impl From<MetricArg> for Strategy {
    fn from(m: MetricArg) -> Self {
        match m {
            MetricArg::LastChange => Strategy::LastChange,
            MetricArg::MultipleChanges => Strategy::MultipleChanges,
            MetricArg::DistinctChanges => Strategy::DistinctChanges,
            MetricArg::WeightedDistinctChanges => Strategy::WeightedDistinctChanges,
        }
    }
}

fn share(s: &str) -> Result<f64> {
    let v: f64 = s.parse()?;
    if !(0.0..=1.0).contains(&v) {
        bail!("must be between 0 and 1");
    }
    Ok(v)
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Compute(args) => compute(args),
        Command::Export(args) => export(args),
    }
}

fn compute(args: ComputeArgs) -> Result<()> {
    let text = fs::read_to_string(&args.legacy_json)
        .with_context(|| format!("reading {}", args.legacy_json.display()))?;
    let history = legacy::read_repo_data(&text)
        .with_context(|| format!("parsing {}", args.legacy_json.display()))?;
    drop(text);
    let params = Params {
        strategy: args.metric.into(),
        thresholds: Thresholds {
            primary: args.primary,
            secondary: args.secondary,
        },
        ..Params::default()
    };
    let results = metric::compute(&history, &params);
    fs::create_dir_all(&args.output)
        .with_context(|| format!("creating {}", args.output.display()))?;
    for (name, content) in legacy::output_files(&history, &results) {
        let path = args.output.join(name);
        fs::write(&path, content).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}

fn export(args: ExportArgs) -> Result<()> {
    let raw = busfactor_rs_git::extract(&args.repo, args.reference.as_deref())?;
    let history = legacy::resolve(&raw);
    let text = legacy::write_repo_data(&history, &Compat::LEGACY);
    fs::write(&args.legacy_json, text)
        .with_context(|| format!("writing {}", args.legacy_json.display()))?;
    Ok(())
}
