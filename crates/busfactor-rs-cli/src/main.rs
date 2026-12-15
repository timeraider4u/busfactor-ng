//! `busfactor-rs` command-line tool.
//!
//! Options can also come from `BUSFACTOR_*` environment variables and from a
//! `.env` file (D13). Precedence: command line, environment, `.env`,
//! defaults.

use std::ffi::OsString;
use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use busfactor_rs_core::compat::Compat;
use busfactor_rs_core::history::RawHistory;
use busfactor_rs_core::legacy;
use busfactor_rs_core::metric::{self, Params, Strategy, Thresholds};
use busfactor_rs_git::CloneOptions;
use clap::{Args, Parser, Subcommand, ValueEnum};
use indicatif::{ProgressBar, ProgressStyle};
use tracing::info;

mod report;

/// Bus factor analysis of git repositories.
#[derive(Debug, Parser)]
#[command(name = "busfactor-rs", version, about)]
struct Cli {
    /// Read settings from this file [default: .env in the current
    /// directory, if present].
    #[arg(long, global = true, value_name = "FILE", env = "BUSFACTOR_ENV_FILE")]
    env_file: Option<PathBuf>,
    /// Print only errors.
    #[arg(short, long, global = true)]
    quiet: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Analyze a repository and write the old tool's JSON files and an HTML
    /// report.
    Analyze(AnalyzeArgs),
    /// Compute the bus factor from Gitana's repo_data.json and write the old
    /// tool's JSON files and an HTML report.
    Compute(ComputeArgs),
    /// Write the HTML report for a directory of the old tool's JSON files,
    /// such as the old tool's own output.
    Report(ReportArgs),
    /// Write a repository's history as Gitana's repo_data.json, for checking
    /// against the old tool.
    Export(ExportArgs),
}

#[derive(Debug, Args)]
struct AnalyzeArgs {
    #[command(flatten)]
    source: SourceArgs,
    #[command(flatten)]
    metric: MetricArgs,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Debug, Args)]
struct ComputeArgs {
    /// Gitana's repo_data.json, as exported for the old busfactor tool.
    #[arg(long, value_name = "FILE", env = "BUSFACTOR_LEGACY_JSON")]
    legacy_json: PathBuf,
    #[command(flatten)]
    metric: MetricArgs,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Debug, Args)]
struct ExportArgs {
    #[command(flatten)]
    source: SourceArgs,
    /// Where to write repo_data.json.
    #[arg(long, value_name = "FILE", env = "BUSFACTOR_LEGACY_JSON")]
    legacy_json: PathBuf,
}

#[derive(Debug, Args)]
struct ReportArgs {
    /// Directory with the JSON files.
    #[arg(value_name = "DIR")]
    input: PathBuf,
    /// Where to write the report [default: report.html in DIR].
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct SourceArgs {
    /// Repository URL (https://, ssh://, file://), or path of a local
    /// repository, which is read in place.
    #[arg(value_name = "URL_OR_PATH", env = "BUSFACTOR_REPO")]
    source: String,
    /// Ref to analyze: a remote-tracking branch like origin/main, or a tag
    /// [default: origin/HEAD's target]. When cloning origin/<branch>, only
    /// that branch is fetched, with the tags in its history.
    #[arg(long = "ref", value_name = "REF", env = "BUSFACTOR_REF")]
    reference: Option<String>,
    /// Clone only this many commits of each ref (URLs only).
    #[arg(long, value_name = "N", env = "BUSFACTOR_DEPTH")]
    depth: Option<NonZeroU32>,
    /// Keep the clone in this new directory instead of a temporary one.
    #[arg(long, value_name = "DIR", env = "BUSFACTOR_CLONE_DIR")]
    clone_dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct MetricArgs {
    /// How changes turn into knowledge.
    #[arg(long, value_enum, default_value_t = MetricArg::LastChange, env = "BUSFACTOR_METRIC")]
    metric: MetricArg,
    /// X: share (0–1) an author needs to be a primary expert [default: 1/D,
    /// with D the number of authors of the artifact].
    #[arg(short = 'x', long, value_name = "X", value_parser = share, env = "BUSFACTOR_X")]
    primary: Option<f64>,
    /// Y: share (0–1) of the primary experts' mean an author needs to be in
    /// the bus factor.
    #[arg(short = 'y', long, value_name = "Y", default_value_t = 0.5, value_parser = share, env = "BUSFACTOR_Y")]
    secondary: f64,
}

#[derive(Debug, Args)]
struct OutputArgs {
    /// Directory for the JSON files and report.html; created if missing.
    #[arg(short, long, value_name = "DIR", env = "BUSFACTOR_OUTPUT")]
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

impl MetricArgs {
    fn params(&self) -> Params {
        Params {
            strategy: self.metric.into(),
            thresholds: Thresholds {
                primary: self.primary,
                secondary: self.secondary,
            },
            ..Params::default()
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
    load_env_file()?;
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .without_time()
        .with_target(false)
        .with_level(false)
        .with_max_level(if cli.quiet {
            tracing::Level::ERROR
        } else {
            tracing::Level::INFO
        })
        .init();
    let ui = Ui { quiet: cli.quiet };
    match cli.command {
        Command::Analyze(args) => analyze(args, &ui),
        Command::Compute(args) => compute(args),
        Command::Export(args) => export(args, &ui),
        Command::Report(args) => write_report(args),
    }
}

/// Loads `--env-file`, `BUSFACTOR_ENV_FILE` or `./.env` into the
/// environment before parsing, without overriding variables already set.
fn load_env_file() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut explicit: Option<OsString> = None;
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if arg == "--env-file" {
            explicit = args.next();
        } else if let Some(value) = arg.to_str().and_then(|a| a.strip_prefix("--env-file=")) {
            explicit = Some(value.into());
        }
    }
    let explicit = explicit.or_else(|| std::env::var_os("BUSFACTOR_ENV_FILE"));
    match explicit {
        Some(path) => {
            dotenvy::from_path(&path)
                .with_context(|| format!("reading {}", Path::new(&path).display()))?;
        }
        None if Path::new(".env").is_file() => {
            dotenvy::from_path(".env").context("reading .env")?;
        }
        None => {}
    }
    Ok(())
}

/// Progress display on stderr; hidden with `--quiet` or without a terminal.
struct Ui {
    quiet: bool,
}

impl Ui {
    fn spinner(&self, message: String) -> ProgressBar {
        let bar = if self.quiet {
            ProgressBar::hidden()
        } else {
            ProgressBar::new_spinner()
        };
        bar.set_style(ProgressStyle::with_template("{spinner} {msg} {elapsed}").expect("valid"));
        bar.set_message(message);
        bar.enable_steady_tick(Duration::from_millis(120));
        bar
    }

    fn bar(&self, message: &'static str) -> ProgressBar {
        let bar = if self.quiet {
            ProgressBar::hidden()
        } else {
            ProgressBar::new(0)
        };
        bar.set_style(
            ProgressStyle::with_template("{msg} [{bar:30}] {pos}/{len} {elapsed}")
                .expect("valid")
                .progress_chars("=> "),
        );
        bar.set_message(message);
        bar
    }
}

fn seconds(since: Instant) -> String {
    format!("{:.1} s", since.elapsed().as_secs_f64())
}

/// Clones when the source is a URL, then reads the history.
fn read_source(args: &SourceArgs, ui: &Ui) -> Result<RawHistory> {
    let local = Path::new(&args.source);
    let _temp;
    let repo: PathBuf = if local.exists() {
        if args.depth.is_some() {
            bail!(
                "--depth needs a URL; to clone a local repository use file://{}",
                local.canonicalize()?.display()
            );
        }
        local.to_owned()
    } else {
        let dest = match &args.clone_dir {
            Some(dir) => dir.clone(),
            None => {
                _temp = tempfile::Builder::new()
                    .prefix("busfactor-rs-")
                    .tempdir()
                    .context("creating a temporary directory")?;
                _temp.path().join("repo")
            }
        };
        let options = CloneOptions {
            branch: args
                .reference
                .as_deref()
                .and_then(|r| r.strip_prefix("origin/"))
                .map(str::to_owned),
            depth: args.depth,
        };
        let started = Instant::now();
        let spinner = ui.spinner(format!("Cloning {}", args.source));
        let cloned = busfactor_rs_git::clone(&args.source, &dest, &options);
        spinner.finish_and_clear();
        cloned?;
        info!("Cloned {} in {}", args.source, seconds(started));
        dest
    };

    let started = Instant::now();
    let bar = ui.bar("Reading commits");
    let raw = busfactor_rs_git::extract_with_progress(
        &repo,
        args.reference.as_deref(),
        &mut |done, total| {
            bar.set_length(total as u64);
            bar.set_position(done as u64);
        },
    );
    bar.finish_and_clear();
    let raw = raw?;
    info!(
        "Read {} commits on {} refs in {}, analyzing {}",
        raw.commits.len(),
        raw.refs.len(),
        seconds(started),
        raw.ref_name(raw.reference)
    );
    Ok(raw)
}

fn write_results(
    history: &busfactor_rs_core::history::History,
    params: &Params,
    output: &Path,
) -> Result<()> {
    let results = metric::compute(history, params);
    fs::create_dir_all(output).with_context(|| format!("creating {}", output.display()))?;
    let files = legacy::output_files(history, &results);
    for (name, content) in &files {
        let path = output.join(name);
        fs::write(&path, content).with_context(|| format!("writing {}", path.display()))?;
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(n, c)| (*n, c.as_str())).collect();
    let page = report::render(&history.project, &files, Some(params))?;
    let path = output.join(report::FILE_NAME);
    fs::write(&path, page).with_context(|| format!("writing {}", path.display()))?;
    info!(
        "Wrote the bus factor of {} files to {}",
        history.files.len(),
        output.display()
    );
    Ok(())
}

fn write_report(args: ReportArgs) -> Result<()> {
    let mut files = Vec::new();
    for name in legacy::OUTPUT_FILES {
        let path = args.input.join(name);
        match fs::read_to_string(&path) {
            Ok(text) => files.push((name, text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && name == ".references.json" => {}
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }
    let project_info = files
        .iter()
        .find(|(name, _)| *name == "project_info.json")
        .map(|(_, text)| text.as_str())
        .expect("read above");
    let project: serde_json::Value = serde_json::from_str(project_info)
        .with_context(|| format!("parsing {}", args.input.join("project_info.json").display()))?;
    let project = project["project_info"]["name"]
        .as_str()
        .context("project_info.json has no project_info.name")?;
    let files: Vec<(&str, &str)> = files.iter().map(|(n, c)| (*n, c.as_str())).collect();
    let page = report::render(project, &files, None)?;
    let path = args
        .output
        .unwrap_or_else(|| args.input.join(report::FILE_NAME));
    fs::write(&path, page).with_context(|| format!("writing {}", path.display()))?;
    info!("Wrote {}", path.display());
    Ok(())
}

fn analyze(args: AnalyzeArgs, ui: &Ui) -> Result<()> {
    let raw = read_source(&args.source, ui)?;
    let history = legacy::resolve(&raw);
    write_results(&history, &args.metric.params(), &args.output.output)
}

fn compute(args: ComputeArgs) -> Result<()> {
    let text = fs::read_to_string(&args.legacy_json)
        .with_context(|| format!("reading {}", args.legacy_json.display()))?;
    let history = legacy::read_repo_data(&text)
        .with_context(|| format!("parsing {}", args.legacy_json.display()))?;
    drop(text);
    write_results(&history, &args.metric.params(), &args.output.output)
}

fn export(args: ExportArgs, ui: &Ui) -> Result<()> {
    let raw = read_source(&args.source, ui)?;
    let history = legacy::resolve(&raw);
    let text = legacy::write_repo_data(&history, &Compat::LEGACY);
    fs::write(&args.legacy_json, text)
        .with_context(|| format!("writing {}", args.legacy_json.display()))?;
    info!(
        "Wrote {} files to {}",
        history.files.len(),
        args.legacy_json.display()
    );
    Ok(())
}
