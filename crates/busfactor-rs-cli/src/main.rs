//! `busfactor-rs` command-line tool.
//!
//! Options can also come from `BUSFACTOR_*` environment variables and from a
//! `.env` file (D13). Precedence: command line, environment, `.env`,
//! defaults.

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use busfactor_rs_core::analysis::{self, Analysis};
use busfactor_rs_core::history::{self, History, RawHistory};
use busfactor_rs_core::legacy::ExportStop;
use busfactor_rs_core::metric::{Params, Strategy, Thresholds};
use busfactor_rs_core::{compat, legacy};
use busfactor_rs_git::{CloneOptions, CloneProgress, Refs};
use clap::{Args, Parser, Subcommand, ValueEnum};
use indicatif::{ProgressBar, ProgressStyle};
use tracing::{info, warn};

mod evaluate;
mod report;
mod serve;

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
    /// legacy: the old tool's numbers exactly. fixed: its quirks corrected
    /// and only one ref analyzed (see docs/fixed-mode.md). Used by analyze,
    /// compute and export --legacy-json, and as the initial mode of serve; a
    /// history file holds both.
    #[arg(long, global = true, value_enum, default_value_t = Mode::Legacy, env = "BUSFACTOR_MODE")]
    mode: Mode,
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
    /// Write a repository's history as a history file, which compute and
    /// serve read, or as Gitana's repo_data.json, for checking against
    /// the old tool.
    Export(ExportArgs),
    /// Open a page on 127.0.0.1 that shows the bus factor and has the server
    /// recompute it whenever the mode, the metric, X or Y change. The page
    /// can ask for other repositories; without one here, it starts with that
    /// question.
    Serve(ServeArgs),
    /// Go from legacy to fixed mode one correction at a time and print, as
    /// Markdown, how many results each correction changes. Ignores --mode.
    Evaluate(EvaluateArgs),
}

#[derive(Debug, Args)]
struct EvaluateArgs {
    #[command(flatten)]
    source: SourceArgs,
    #[command(flatten)]
    metric: MetricArgs,
    /// List up to this many changed results per step and level.
    #[arg(long, value_name = "N", default_value_t = 3)]
    examples: usize,
}

#[derive(Debug, Args)]
// Without a repository, the page asks for one.
#[command(mut_arg("source", |a| a.required(false)))]
struct ServeArgs {
    #[command(flatten)]
    source: Option<SourceArgs>,
    /// Serve this history file of `export --history` instead of reading a
    /// repository.
    #[arg(
        long,
        value_name = "FILE",
        env = "BUSFACTOR_HISTORY",
        conflicts_with = "source"
    )]
    history: Option<PathBuf>,
    /// The page's initial metric, X and Y; --mode sets its initial mode.
    #[command(flatten)]
    metric: MetricArgs,
    /// Address to listen on. Any other than a loopback address lets other
    /// machines reach the server; the container image listens on 0.0.0.0
    /// inside its own network.
    #[arg(
        long,
        value_name = "ADDRESS",
        default_value = "127.0.0.1",
        env = "BUSFACTOR_LISTEN"
    )]
    listen: std::net::IpAddr,
    /// Port to listen on; 0 picks a free one.
    #[arg(
        long,
        value_name = "PORT",
        default_value_t = 8730,
        env = "BUSFACTOR_PORT"
    )]
    port: u16,
    /// Do not open the page in the default browser.
    #[arg(long, env = "BUSFACTOR_NO_OPEN")]
    no_open: bool,
    /// Keep each URL's clone in a sub-folder of this directory and read it
    /// from there again, also after a restart, until the page asks to read
    /// it again [default: a temporary directory, removed after reading].
    #[arg(long, value_name = "DIR", env = "BUSFACTOR_CLONES")]
    clones: Option<PathBuf>,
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
    #[command(flatten)]
    input: HistoryFiles,
    #[command(flatten)]
    metric: MetricArgs,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Debug, Args)]
struct ExportArgs {
    #[command(flatten)]
    source: SourceArgs,
    #[command(flatten)]
    output: HistoryFiles,
}

/// One of the two history formats.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
struct HistoryFiles {
    /// A history file of `export --history`: every branch and tag,
    /// gzip-compressed JSON (plain JSON is read too).
    #[arg(long, value_name = "FILE", env = "BUSFACTOR_HISTORY")]
    history: Option<PathBuf>,
    /// Gitana's repo_data.json, as exported for the old busfactor tool.
    #[arg(long, value_name = "FILE", env = "BUSFACTOR_LEGACY_JSON")]
    legacy_json: Option<PathBuf>,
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

#[derive(Clone, Debug, Args)]
struct SourceArgs {
    /// Repository URL (https://, ssh://, file://), or path of a local
    /// repository, which is read in place.
    #[arg(value_name = "URL_OR_PATH", env = "BUSFACTOR_REPO")]
    source: String,
    /// Ref to analyze: a remote-tracking branch like origin/main, or a tag
    /// [default: origin/HEAD's target]. In fixed mode any revision, such as
    /// a local branch or a commit [default: HEAD]. When cloning
    /// origin/<branch>, only that branch is fetched.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Mode {
    Legacy,
    Fixed,
}

impl From<Mode> for compat::Mode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Legacy => compat::Mode::Legacy,
            Mode::Fixed => compat::Mode::Fixed,
        }
    }
}

impl Mode {
    fn refs(self) -> Refs {
        match self {
            Mode::Legacy => Refs::All,
            Mode::Fixed => Refs::One,
        }
    }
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
    fn thresholds(&self) -> Thresholds {
        Thresholds {
            primary: self.primary,
            secondary: self.secondary,
        }
    }

    fn params(&self, mode: Mode) -> Params {
        compat::Mode::from(mode).params(self.metric.into(), self.thresholds())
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
    let ui = Ui::new(cli.quiet);
    let mode = cli.mode;
    match cli.command {
        Command::Analyze(args) => analyze(args, mode, &ui),
        Command::Compute(args) => compute(args, mode),
        Command::Export(args) => export(args, mode, &ui),
        Command::Report(args) => write_report(args),
        Command::Evaluate(args) => run_evaluation(args, &ui),
        Command::Serve(args) => run_server(args, mode, &ui),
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

/// Where cloning and reading a repository report how far they are: the
/// terminal, or the page of `serve`.
trait Progress {
    /// A clone of `url` starts.
    fn cloning(&self, url: &str);
    /// The clone is at this step.
    fn clone_step(&self, step: &CloneProgress);
    /// `done` of `total` commits are read.
    fn reading(&self, done: usize, total: usize);
    /// The clone or the reading is over.
    fn finish(&self);
}

/// Progress display on stderr; hidden with `--quiet` or without a terminal.
struct Ui {
    quiet: bool,
    shown: RefCell<Option<(ProgressBar, String)>>,
}

impl Ui {
    fn new(quiet: bool) -> Self {
        Ui {
            quiet,
            shown: RefCell::new(None),
        }
    }

    fn show(&self, bar: ProgressBar, style: &str, message: String) {
        bar.set_style(
            ProgressStyle::with_template(style)
                .expect("valid")
                .progress_chars("=> "),
        );
        bar.set_message(message.clone());
        self.finish();
        *self.shown.borrow_mut() = Some((bar, message));
    }

    fn hidden_or(&self, bar: impl FnOnce() -> ProgressBar) -> ProgressBar {
        if self.quiet {
            ProgressBar::hidden()
        } else {
            bar()
        }
    }
}

impl Progress for Ui {
    fn cloning(&self, url: &str) {
        let bar = self.hidden_or(ProgressBar::new_spinner);
        bar.enable_steady_tick(Duration::from_millis(120));
        self.show(bar, "{spinner} {msg} {elapsed}", format!("Cloning {url}"));
    }

    fn clone_step(&self, step: &CloneProgress) {
        if let Some((bar, message)) = &*self.shown.borrow() {
            bar.set_message(format!("{message}: {} {}", step.task, step.amount));
        }
    }

    fn reading(&self, done: usize, total: usize) {
        let reading = matches!(&*self.shown.borrow(), Some((_, m)) if m == READING);
        if !reading {
            let bar = self.hidden_or(|| ProgressBar::new(0));
            self.show(
                bar,
                "{msg} [{bar:30}] {pos}/{len} {elapsed}",
                READING.to_owned(),
            );
        }
        if let Some((bar, _)) = &*self.shown.borrow() {
            bar.set_length(total as u64);
            bar.set_position(done as u64);
        }
    }

    fn finish(&self) {
        if let Some((bar, _)) = self.shown.borrow_mut().take() {
            bar.finish_and_clear();
        }
    }
}

const READING: &str = "Reading commits";

fn seconds(since: Instant) -> String {
    format!("{:.1} s", since.elapsed().as_secs_f64())
}

/// Clones when the source is a URL, then reads the history.
fn read_source(args: &SourceArgs, mode: Mode, ui: &dyn Progress) -> Result<RawHistory> {
    let repo = open_source(args, mode == Mode::Legacy, ui)?;
    read_history(&repo.path, args.reference.as_deref(), mode.refs(), ui)
}

/// A repository on disk: a local one, or a clone that is removed on drop
/// unless `--clone-dir` named its place.
struct Repo {
    path: PathBuf,
    _temp: Option<tempfile::TempDir>,
}

/// The local repository, or a clone of the URL; `tags` fetches tags too.
fn open_source(args: &SourceArgs, tags: bool, ui: &dyn Progress) -> Result<Repo> {
    let local = Path::new(&args.source);
    if local.exists() {
        if args.depth.is_some() {
            bail!(
                "--depth needs a URL; to clone a local repository use file://{}",
                local.canonicalize()?.display()
            );
        }
        return Ok(Repo {
            path: local.to_owned(),
            _temp: None,
        });
    }
    let (path, temp) = match &args.clone_dir {
        Some(dir) => (dir.clone(), None),
        None => {
            let temp = tempfile::Builder::new()
                .prefix("busfactor-rs-")
                .tempdir()
                .context("creating a temporary directory")?;
            // The directory name becomes the project name.
            (temp.path().join(repo_name(&args.source)), Some(temp))
        }
    };
    let options = CloneOptions {
        branch: args
            .reference
            .as_deref()
            .and_then(|r| r.strip_prefix("origin/"))
            .map(str::to_owned),
        depth: args.depth,
        tags,
    };
    let started = Instant::now();
    ui.cloning(&args.source);
    let cloned = busfactor_rs_git::clone_with_progress(&args.source, &path, &options, &mut |s| {
        ui.clone_step(s)
    });
    ui.finish();
    cloned?;
    info!("Cloned {} in {}", args.source, seconds(started));
    Ok(Repo { path, _temp: temp })
}

/// The repository's name in a URL: its last path segment without `.git`.
fn repo_name(url: &str) -> &str {
    let last = url
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or_default();
    match last.strip_suffix(".git").unwrap_or(last) {
        "" => "repo",
        name => name,
    }
}

fn read_history(
    repo: &Path,
    reference: Option<&str>,
    refs: Refs,
    ui: &dyn Progress,
) -> Result<RawHistory> {
    let started = Instant::now();
    ui.reading(0, 0);
    let raw = busfactor_rs_git::extract_with_progress(repo, reference, refs, &mut |done, total| {
        ui.reading(done, total)
    });
    ui.finish();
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

/// Writes the output files of `analysis` in `mode`, and the report.
fn write_analysis(
    analysis: &Analysis,
    mode: Mode,
    metric: &MetricArgs,
    output: &Path,
) -> Result<()> {
    let core_mode = compat::Mode::from(mode);
    let (history, stop) = analysis.history(core_mode);
    warn_stop(history, stop);
    let files = analysis.compute(core_mode, metric.metric.into(), metric.thresholds());
    write_results(history, &files, &metric.params(mode), output)
}

fn write_results(
    history: &History,
    files: &[(&'static str, String)],
    params: &Params,
    output: &Path,
) -> Result<()> {
    fs::create_dir_all(output).with_context(|| format!("creating {}", output.display()))?;
    for (name, content) in files {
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

fn analyze(args: AnalyzeArgs, mode: Mode, ui: &Ui) -> Result<()> {
    let analysis = Analysis::new(read_source(&args.source, mode, ui)?);
    write_analysis(&analysis, mode, &args.metric, &args.output.output)
}

/// From a history file, as `--mode` says. From Gitana's repo_data.json,
/// Gitana's file set and identities are taken as they are and `--mode
/// fixed` changes only how the metric counts.
fn compute(args: ComputeArgs, mode: Mode) -> Result<()> {
    let output = &args.output.output;
    match (&args.input.history, &args.input.legacy_json) {
        (Some(path), _) => {
            let analysis = Analysis::new(read_history_file(path)?);
            write_analysis(&analysis, mode, &args.metric, output)
        }
        (None, Some(path)) => {
            let text =
                fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
            let history = legacy::read_repo_data(&text)
                .with_context(|| format!("parsing {}", path.display()))?;
            let params = args.metric.params(mode);
            write_results(
                &history,
                &analysis::outputs(&history, &params),
                &params,
                output,
            )
        }
        (None, None) => unreachable!("clap requires one"),
    }
}

/// Reads a history file, gzip-compressed or not.
fn read_history_file(path: &Path) -> Result<RawHistory> {
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    parse_history_file(&bytes).with_context(|| format!("reading {}", path.display()))
}

/// The largest history file, uncompressed, that is read: a bound for
/// compressed data that expands without end.
const HISTORY_TEXT_LIMIT: u64 = 4 << 30;

/// A history file's contents, gzip-compressed or not.
fn parse_history_file(bytes: &[u8]) -> Result<RawHistory> {
    let text = if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut text = String::new();
        flate2::read::GzDecoder::new(bytes)
            .take(HISTORY_TEXT_LIMIT)
            .read_to_string(&mut text)
            .context("decompressing")?;
        if text.len() as u64 == HISTORY_TEXT_LIMIT {
            bail!("larger than {} GiB uncompressed", HISTORY_TEXT_LIMIT >> 30);
        }
        text
    } else {
        String::from_utf8(bytes.to_vec()).context("not UTF-8")?
    };
    RawHistory::from_file_json(&text).context("parsing")
}

/// The history to compute from, by Gitana's rules or git's.
fn resolve(mode: Mode, raw: &RawHistory) -> History {
    let (history, stop) = compat::Mode::from(mode).resolve(raw);
    warn_stop(&history, stop.as_ref());
    history
}

/// Says where Gitana's export would have stopped, if it would have.
fn warn_stop(history: &History, stop: Option<&ExportStop>) {
    if let Some(stop) = stop {
        warn!(
            "Warning: stopped at {} after {} files, as Gitana's export did: commit {} has an \
             author or committer without email. --mode fixed reads every file.",
            stop.file,
            history.files.len(),
            &stop.commit[..stop.commit.len().min(10)],
        );
    }
}

fn run_evaluation(args: EvaluateArgs, ui: &Ui) -> Result<()> {
    let repo = open_source(&args.source, true, ui)?;
    let reference = args.source.reference.as_deref();
    let all = read_history(&repo.path, reference, Refs::All, ui)?;
    // The same ref, read alone.
    let analyzed = all.ref_name(all.reference).to_owned();
    let one = read_history(&repo.path, Some(&analyzed), Refs::One, ui)?;
    let text = evaluate::run(
        &resolve(Mode::Legacy, &all),
        &history::resolve(&one),
        &args.metric.params(Mode::Legacy),
        args.examples,
    );
    print!("{text}");
    Ok(())
}

fn run_server(args: ServeArgs, mode: Mode, ui: &Ui) -> Result<()> {
    let initial = match (args.history, args.source) {
        (Some(path), _) => Some(serve::Loaded {
            analysis: Analysis::new(read_history_file(&path)?),
            source: None,
        }),
        (None, Some(source)) => Some(serve::Loaded {
            analysis: Analysis::new(
                read_all_refs_kept(&source, args.clones.as_deref(), false, ui)?.0,
            ),
            source: Some(source),
        }),
        (None, None) => None,
    };
    let data = serde_json::json!({
        "settings": report::settings(Some(&args.metric.params(mode))),
        "modes": compat::Mode::ALL.map(compat::Mode::name),
        "metrics": Strategy::ALL.map(Strategy::name),
        "history": initial.as_ref().map(|_| 0),
        "source": initial.as_ref().and_then(|l| l.source.as_ref()).map(|s| serde_json::json!({
            "source": s.source,
            "ref": s.reference,
            "depth": s.depth,
        })),
    });
    let page = report::render_live(&data)?;
    serve::run(
        page,
        initial,
        args.clones,
        args.listen,
        args.port,
        !args.no_open,
    )
}

/// Every branch and tag, so that one history serves both modes.
fn read_all_refs(source: &SourceArgs, ui: &dyn Progress) -> Result<RawHistory> {
    let repo = open_source(source, true, ui)?;
    read_history(&repo.path, source.reference.as_deref(), Refs::All, ui)
}

/// [`read_all_refs`] for `serve --clones`: a URL is cloned into a
/// sub-folder of `clones` ([`clone_folder`]) and read from there on later
/// calls, until `again` clones it anew. Also says whether a kept clone was
/// read. Local repositories and `--clone-dir` are read as without `clones`.
fn read_all_refs_kept(
    source: &SourceArgs,
    clones: Option<&Path>,
    again: bool,
    ui: &dyn Progress,
) -> Result<(RawHistory, bool)> {
    let Some(clones) =
        clones.filter(|_| source.clone_dir.is_none() && !Path::new(&source.source).exists())
    else {
        return Ok((read_all_refs(source, ui)?, false));
    };
    let folder = clone_folder(&source.source, source.reference.as_deref(), source.depth);
    let kept = clones.join(&folder);
    let name = repo_name(&source.source);
    let reused = !again && kept.join(name).exists();
    if reused {
        info!("Reading the kept clone in {}", kept.display());
    } else {
        // Cloned beside it first, so that a clone cut short is never taken
        // for a kept one.
        let partial = clones.join(format!(".partial-{folder}"));
        remove_dir_if_present(&partial)?;
        fs::create_dir_all(&partial).with_context(|| format!("creating {}", partial.display()))?;
        let clone = SourceArgs {
            clone_dir: Some(partial.join(name)),
            ..source.clone()
        };
        open_source(&clone, true, ui)?;
        remove_dir_if_present(&kept)?;
        fs::rename(&partial, &kept)
            .with_context(|| format!("moving {} to {}", partial.display(), kept.display()))?;
        info!("Kept the clone in {}", kept.display());
    }
    let raw = read_history(&kept.join(name), source.reference.as_deref(), Refs::All, ui)?;
    Ok((raw, reused))
}

fn remove_dir_if_present(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("removing {}", dir.display()))
        }
        _ => Ok(()),
    }
}

/// The sub-folder of `serve --clones` for a URL, ref and depth: the URL
/// without scheme, credentials and `.git`, then `@` and the ref, then
/// `+depth` and the depth, each character other than a letter, digit, `.`,
/// `-` or `_` replaced by `_`. Such as
/// `github.com_pytest-dev_pytest@origin_9.2.x+depth500`.
fn clone_folder(url: &str, reference: Option<&str>, depth: Option<NonZeroU32>) -> String {
    let clean = |text: &str| -> String {
        text.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    // Credentials (user:token@host, or git@ of host:path) never go into a
    // folder name.
    let host_end = rest.find('/').unwrap_or(rest.len());
    let rest = match rest[..host_end].rfind('@') {
        Some(at) => &rest[at + 1..],
        None => rest,
    };
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    // No hidden folder, which .partial- folders are, and never `.` or `..`;
    // file:///path starts with `_` otherwise.
    let mut folder = clean(rest).trim_start_matches(['.', '_']).to_owned();
    if folder.is_empty() {
        folder = "repo".into();
    }
    if let Some(reference) = reference {
        folder = format!("{folder}@{}", clean(reference));
    }
    if let Some(depth) = depth {
        folder = format!("{folder}+depth{depth}");
    }
    folder
}

/// A history file's bytes: gzip-compressed JSON.
fn gzip_history(raw: &RawHistory) -> Result<Vec<u8>> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(raw.to_file_json().as_bytes())?;
    Ok(gz.finish()?)
}

fn export(args: ExportArgs, mode: Mode, ui: &Ui) -> Result<()> {
    if let Some(path) = &args.output.history {
        let raw = read_all_refs(&args.source, ui)?;
        fs::write(path, gzip_history(&raw)?)
            .with_context(|| format!("writing {}", path.display()))?;
        info!(
            "Wrote {} commits on {} refs to {}",
            raw.commits.len(),
            raw.refs.len(),
            path.display()
        );
        return Ok(());
    }
    let path = args.output.legacy_json.as_ref().expect("clap requires one");
    let raw = read_source(&args.source, mode, ui)?;
    let history = resolve(mode, &raw);
    let text = legacy::write_repo_data(&history, &compat::Mode::from(mode).compat());
    fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    info!("Wrote {} files to {}", history.files.len(), path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::{clone_folder, repo_name};

    #[test]
    fn clone_folders_from_urls() {
        assert_eq!(
            clone_folder(
                "https://github.com/pytest-dev/pytest.git",
                Some("origin/9.2.x"),
                NonZeroU32::new(500)
            ),
            "github.com_pytest-dev_pytest@origin_9.2.x+depth500"
        );
        assert_eq!(
            clone_folder("https://user:secret@example.org/a/b/", None, None),
            "example.org_a_b"
        );
        assert_eq!(
            clone_folder("git@github.com:org/tool.git", Some("v1.0"), None),
            "github.com_org_tool@v1.0"
        );
        assert_eq!(clone_folder("https://x.org/a@b", None, None), "x.org_a_b");
        assert_eq!(clone_folder("file:///srv/x.git", None, None), "srv_x");
        assert_eq!(clone_folder("file:///../", None, None), "repo");
        assert_eq!(clone_folder("..", None, None), "repo");
    }

    #[test]
    fn repo_names_from_urls() {
        assert_eq!(
            repo_name("https://github.com/pytest-dev/pytest.git"),
            "pytest"
        );
        assert_eq!(repo_name("https://github.com/django/django/"), "django");
        assert_eq!(repo_name("git@github.com:org/tool.git"), "tool");
        assert_eq!(repo_name("file:///srv/mirrors/x.git"), "x");
        assert_eq!(repo_name("file:///"), "repo");
    }
}
