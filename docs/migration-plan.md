# busfactor-ng migration plan

Dec 13, 2026 · @Harald Weiner

Rewrite busfactor as a Rust workspace: one pure metric core, a git history reader on gitoxide instead of Gitana + MySQL, and a CLI for Linux Mint 22. v1 writes self-contained HTML reports with exactly the old tool's numbers; v2 adds a local web server that recomputes the metrics whenever its browser UI changes a setting. Nothing gets implemented until every decision below is marked Settled.

Repository: [github.com/timeraider4u/busfactor-ng](https://github.com/timeraider4u/busfactor-ng)

## Decisions to settle first

All decisions are settled. Comment on a row to reopen one.

| # | Decision | Options | Choice | Status |
| --- | --- | --- | --- | --- |
| D1 | What runs where | static HTML report from the CLI · local web server with a browser UI · GitHub Pages, fully in the browser | v1: the CLI writes static HTML reports. v2: a `serve` command on localhost whose browser UI asks the server to recompute, with the native core and the history in the server's memory. Sharing goes through the container image. No GitHub Pages (browsers cannot clone from github.com without a CORS proxy) and no report that recomputes without the server. | Settled |
| D2 | UI technology | eframe/egui · Leptos · vanilla JS | Vanilla JS in the browser, no native window. A browser UI also runs from a container without X11. | Settled |
| D3 | Git backend | gix (gitoxide) · git2 · parse `git log` output | gix. git2 only as fallback if gix rename tracking cannot match Gitana's. | Settled |
| D4 | Old quirks | always legacy · always fixed · both | v1.0 reproduces the old tool's numbers exactly, as its only mode. It fixes only what never changes a produced number: the divide-by-zero crash, the Y = 1 rejection, arbitrary tie order. v1.1 adds fixed mode. | Settled |
| D5 | Developer identity | author name · name + email · `.mailmap` · alias file | `.mailmap`. Legacy mode reproduces Gitana's alias matching. Old `.usralias` files are not supported. | Settled |
| D6 | Line-level detail | v1 · later · never | Not in v1 or v2; optional for v3. | Settled |
| D7 | Getting the repository | local path · clone from URL with `--depth N` | Both. `--depth` reproduces the baselines, which used depth 500. | Settled |
| D8 | Output format | old JSON files · new schema · both | The old JSON files and names, by default. A new versioned format is optional for v3. | Settled |
| D9 | Filters | none · excluded extensions and path globs · bot filter | Not in v1 or v2; optional for v3. | Settled |
| D10 | References per run | one ref · several refs compared | v1.0 (legacy) reads all branches and tags as Gitana did; parity of the duplicates and `.references.json` needs it. Fixed mode (v1.1) analyzes one ref per run: `HEAD` by default, `--ref <name>` for another. Comparing several refs is optional for v3. | Settled |
| D11 | Names | busfactor-ng · busfactor-rs | Repo stays busfactor-ng. All crates use the `busfactor-rs-` prefix: `busfactor-rs-core`, `busfactor-rs-git`, `busfactor-rs-cli`. Binary and container image: `busfactor-rs`. Environment variables keep the `BUSFACTOR_*` prefix. | Settled |
| D12 | Packaging | plain binary · .deb · container · GitHub Pages | Plain binary for v1. A container image is optional, as the last v2 step. No GitHub Pages. | Settled |
| D13 | Configuration | `.env` · TOML · command line | A `.env` file (read with dotenvy), `BUSFACTOR_*` environment variables, command-line overrides. Precedence: command line, environment, `.env`, defaults. `--env-file <path>` picks another file. The old `.env.*` files are not supported. | Settled |
| D14 | Report form | one self-contained file · folder with assets | One self-contained `.html` with data, JS and SVG embedded. It opens from disk; a page opened via `file://` cannot load separate data files. | Settled |
| D15 | Charts | plain SVG · D3 v7 · d3-hierarchy only | Plain SVG, no chart library. | Settled |
| D16 | License | MIT | MIT, as the repository. Keep the MIT notice of SOM-Research/busfactor in a NOTICE file or the README credits. | Settled |
| D17 | Core layout | split by direction (compute from vs create repo\_data.json) · separate legacy and new modules plus an adapter · one core with a neutral history model and compat flags | One `busfactor-rs-core`, no I/O, wasm-safe, with four modules: `history` (files → changes, each stored once with the refs that contain it), `metric`, `compat` (one flag per legacy quirk) and `legacy` (Gitana repo\_data.json ⇄ History, old output JSON). The metric is not duplicated per mode. | Settled |
| D18 | Choosing compat flags | --mode only · --mode plus per-flag overrides | `--mode legacy\|fixed` only. The flags stay internal; tests and the old-versus-new evaluation set them one by one in code. Per-flag overrides can be added later without breaking anything. | Settled |
| D19 | Where identities are resolved | in the core · during extraction | In the core. History keeps raw author and committer names and emails plus the repository's `.mailmap` text; the core applies Gitana's alias matching in legacy mode and `.mailmap` in fixed mode. M2 confirms that Gitana's matching needs only names and emails. | Settled |

Questions for you, which the plan cannot answer from the repository:

- [x] Which metric and X/Y were used for `output/pytest`, `output/django` and `output/busfactor`?

  Answered by recomputing every file of every run: all seven runs use X = 1/D and Y = 0.5. `busfactor` and `django` use last change (the GUI default); `pytest` uses weighted distinct changes, so it duplicates `pytest-weighted-distinct-change`. Each run matches its metric for 100% of files (34/34, 135/135, 563/563).
- [x] Is a "multiple changes" baseline for pytest wanted? It is the one metric with no run yet, and the one most affected by the duplicate-change quirk.

  No extra run. The metric stays in the core, since the old GUI offers it, and is covered by unit tests on hand-built histories instead of a baseline.
- [x] The django baseline holds only 135 of django's files (depth 500). Is a shallow file set acceptable as the reference, or should we produce one full-history baseline?

  Yes, the depth-500 run is the reference. The extractor's `--mode legacy` mode must therefore reproduce the shallow file set: only files touched after the shallow boundary count.

## What the old tool really does

The metric itself is about 600 lines of Python (`bus_factor_metric.py`); almost all the weight is in getting git history into a JSON file. Today that means Gitana importing every commit into MySQL 5.7 (pytest: 4,270 commits at roughly 4 commits/s, about 15–20 minutes), then exporting one JSON line per file (pytest: 563 files, 49 MB).

The metric, which the rewrite must keep exactly:

1. Per file, count "knowledge" per author from the file's change list with one of four strategies: last change, multiple changes, distinct changes (consecutive changes by one author collapse into one), weighted distinct changes (distinct changes weighted 1, 2, 3, … from oldest to newest).
2. Convert counts to percentages, rounded to 2 decimals.
3. Primary experts: authors at or above X, where X defaults to 1/D (D = authors of that artifact).
4. Bus factor set: authors at or above Y × the mean percentage of the primary experts (Y defaults to 0.5).
5. Aggregate: sum the bus-factor percentages of each file into every ancestor directory, into its extension and into its reference, then repeat steps 2–4 at that level. User relevance repeats them over the whole repository.
6. Write `dirs.json`, `files.json`, `exts.json`, `user_relevance.json`, `extension_relevance.json` (top 3 extensions by file count), `project_info.json` and `.references.json`.

Findings that affect the rewrite:

- **Only file-level works.** Gitana's exporter never writes the `lines` field and the GUI offers only "file" as detail level. The line-level code paths are dead, and one of them references an attribute that does not exist (`Metrics.OWNERSHIP_CALCULATION`).
- **Changes are duplicated once per reference.** The export joins each change with every branch and tag that contains its commit. In `output/pytest`, 54,199 of 56,705 file changes are duplicates (about 22×). "Multiple changes" is inflated by this; "last change" is not; the two distinct metrics are mostly unaffected because duplicates sit next to each other.
- **Shallow clones shrink the file set.** At depth 500, django exports 135 files, all touched within those 500 commits. Files untouched since the shallow boundary are missing.
- **Gitana's import skips or reclassifies changes.** Merges record none. A rename records only the rename, not edits made with it. A change that only removes lines counts as a deletion, and a file whose latest such deletion is newer than its other changes is left out; so is every file ever renamed away. Paths git quotes (non-ASCII) get no changes. A commit at a shallow boundary is diffed against its parent when another ref brought that in.
- **The django baseline is a truncated export.** Commit `9ad5d0a` has no author email; Gitana stores such an author without returning an id, and its exporter fails on the first file whose history holds that commit, without writing any later file. 135 of 870 files made it. Which ones depended on Gitana's parallel import order, so a rewrite can reproduce the abort but not exactly where it fell: ours writes 139 files, the 135 with identical numbers plus 4 more.
- **The branch panel never loads.** The viewer requests `data/references.json`; the metric writes `.references.json`.
- **Identity is one person per email.** Gitana stores users by email (by name when the email is empty), compared case-insensitively by MySQL, and keeps the name it saw first; a git-only import does no other alias matching. Committers are added to the user list too, which is why "GitHub" shows up with 0% knowledge.
- **The project name is always `target_repo`**, the alias passed to Gitana.
- **Extensions are treated two ways:** `exts.json` lowercases and takes the last dot segment; `extension_relevance.json` uses the raw extension.
- **Edge cases crash:** a fixed X that no author reaches leaves the primary list empty and divides by zero. The GUI rejects Y = 1 although the README allows it.
- **Output order of ties is arbitrary** (Python 2 dict order), so comparisons must ignore order among equal values.
- **Rounding follows Python 2.7 `round()`**, half away from zero on the exact binary value. Rust's formatting rounds ties to even, so parity needs a matching helper.
- **The older demo had more**: line-level results, user alias files, excluded extensions and excluded paths per branch. None of it is in the current tool.

## Target architecture

One metric core serves every front end; only `busfactor-rs-git` and `busfactor-rs-cli` are native-only. v1 needs only the left column; v2 adds the browser UI, which asks the CLI's server to recompute.

```text
┌────────────────────────────┐      ┌────────────────────────────┐
│ Git repository             │      │ Gitana repo_data.json      │
│ local path, or clone       │      │ baseline exports from      │
│ with --depth N             │      │ the podman runs            │
└──────────────┬─────────────┘      └──────────────┬─────────────┘
               │                                   │
               ▼                                   │
┌────────────────────────────┐                     │
│ busfactor-rs-git           │                     │
│ gix walk, renames, mailmap │                     │ compute --legacy-json
│ native only                │                     │
└──────────────┬─────────────┘                     │
               │ history                           │
               ▼                                   ▼
╔════════════════════════════════════════════════════════════════╗
║ busfactor-rs-core                                              ║
║ 4 strategies, X and Y thresholds,                              ║
║ file, dir, ext, ref and user levels                            ║
║ pure Rust without I/O, run natively; also builds for wasm32    ║
╚══════════════╤═════════════════════════════════════════════════╝
               │
               ▼
┌─────────────────────────────────┐            ┌────────────────────────────┐
│ busfactor-rs-cli                │  settings, │ Browser UI (v2)            │
│ analyze, compute, report        │◀┄┄┄┄┄┄┄┄┄┄▶│ vanilla JS + plain SVG     │
│ v2: serve recomputes on request │ page, files│ live X, Y, metric tuning   │
└──────────────┬──────────────────┘            └────────────────────────────┘
               │
               ▼
┌────────────────────────────┐
│ Results (v1)               │
│ old JSON files and one     │
│ self-contained HTML report │
└────────────────────────────┘
```

The browser UI never touches git or the core: it sends settings, and history files opened from disk, to the CLI's local server, which recomputes with the native core and answers with the old tool's output files. The legacy-JSON path lets the core be checked against the baselines before any git code exists.

Inside the core (D17–D19), the metric computes from a neutral `History`, never from Gitana's format. Each change is stored once with the refs that contain its commit; legacy mode expands it into one copy per ref, as Gitana did. One extracted history therefore serves both modes, and v2 can switch modes live.

```text
busfactor-rs-core     (no I/O, wasm-safe)
├── history           neutral model: files → changes (+ refs per change),
│                     raw author/committer identities, .mailmap text;
│                     RawHistory: what git reports per commit
├── metric            4 strategies, X/Y, aggregation, Py2.7 rounding
├── compat            Compat flags; legacy expansion of duplicates,
│                     Gitana identity matching or .mailmap
└── legacy            Gitana repo_data.json ⇄ History; old output JSON;
                      resolve: RawHistory → History by Gitana's rules
busfactor-rs-git      repo → RawHistory (gix)
busfactor-rs-cli      --mode legacy|fixed → Compat
```

## What we drop

The rewrite keeps the metric, its parameters and its output files, and drops the whole delivery stack around them.

| Old part | Why it goes | Replaced by |
| --- | --- | --- |
| Gitana + MySQL 5.7 | Only its git import and one JSON exporter are used; the issue-tracker, Slack, StackOverflow and Bugzilla importers never ran. Import takes minutes per thousand commits. | Direct history walk with gix, in memory |
| 50 MB intermediate `repo_data.json` with patches and commit messages | File-level metrics need only author, committer, date and SHA per change | Compact history file (v2), plus `export --legacy-json` for debugging |
| Tk GUI, Selenium, chromedriver (including the bundled `chromedriver.exe`), SimpleHTTPServer, psutil, notification-file IPC | Exists only to glue a desktop dialog to a browser tab | CLI with HTML reports (v1), local web server with a browser UI (v2) |
| podman-compose stack: 4 containers, X11 socket, `xhost +local:` | Needed only for Python 2.7 and MySQL | One binary |
| jQuery, Bootstrap 3, D3 v3 viewer | Unmaintained versions; branch panel broken | New UI; old viewer still renders the compatible JSON for side-by-side checks |
| Dead line-level code, `target_repo` name, `bus_factor_log` file | Unused or wrong | Line-level optional in v3 (D6), real repo name, tracing logs |
| Python 2.7, BeautifulSoup 3 and the pinned 2019–2021 packages | End of life | Rust |

## Rust crates

Every runtime dependency of the old tool has a maintained crate; only the metric core is written from scratch. Crates marked native only stay out of the core, which is also built for wasm32 to keep it free of native dependencies.

| Need | Old | Rust crate | Target |
| --- | --- | --- | --- |
| Read history, follow renames, tree diffs | Gitana, GitPython, MySQL | `gix` (gitoxide); fallback `git2` | native only |
| Clone with depth | `git clone --depth` in a shell script | `gix` clone with shallow option | native only |
| Identity merging | Gitana `user_alias` table | `gix` mailmap support | native only |
| JSON in and out | simplejson | `serde`, `serde_json` | native, wasm |
| Deterministic map order | Python 2 dict | `indexmap` / `BTreeMap` | native, wasm |
| CLI | Tk dialog, `.env` variables | `clap` (derive, env) | native only |
| Configuration (D13) | `.env` | `dotenvy` + `clap` env mapping (`BUSFACTOR_*`) | native only |
| Parallel per-file work | none | `rayon` (feature-gated) | native only |
| Logs and progress | `logging`, monitor thread polling MySQL | `tracing`, `tracing-subscriber`, `indicatif` | native only |
| Errors | tracebacks | `thiserror` (libraries), `anyhow` (binaries) | native, wasm |
| HTML report (v1) | copied `index.html` + assets | `minijinja` template; data, JS and CSS embedded with `include_str!` | native only |
| Local web server (v2) | SimpleHTTPServer, Selenium, chromedriver | `axum`, `tower-http`, `open` | native only |
| Browser UI (v2) | jQuery, Bootstrap 3, D3 v3 | vanilla JS + plain SVG, reusing the report's views | browser |
| Tests | none | `insta` (JSON snapshots), `proptest` (metric invariants), `assert_cmd` (CLI) | dev |

Line histories (`imara-diff`) and path filters (`globset`) come back only if v3 takes up D6 or D9.

## Validation against the baseline runs

Parity is proven in two separate steps, so a difference can always be traced to either the metric or the extraction.

1. **Metric parity.** `busfactor-rs compute --legacy-json output/<run>/repo_data.json` reads Gitana's file and must reproduce that run's six JSON files: same members, percentages equal after Python 2.7 rounding, order ignored among ties. This covers busfactor, django and the four pytest runs, with no git involved. A parity test compares against the baseline files directly: the busfactor run is committed as a fixture, the other runs are checked when present locally.
2. **Extraction parity.** For the same repo, ref and depth, the gix extractor in `--mode legacy` mode must produce the same file set and, per file, the same change list as Gitana's export, duplicates per reference included. Differences go into a short, explained list (for example rename detection thresholds).
3. **Fixed mode.** In v1.1, run fixed mode on the same repos and document every number that changes, with the finding that causes it. This is the evaluation material for "old versus new".
4. **Speed.** Record wall time per repo against the podman pipeline (pytest: about 15–20 minutes today).

Step 1 is already shown to be feasible: a 40-line Python check reproduces `files.json` exactly for all seven runs, once rounding follows Python 2.7 (exact binary value: 5.265 rounds to 5.26, which changes one pytest file). The older baselines in `busfactor_demo/evaluation` and `results/decidim` hold only output files, no input history, so they can serve as format references but not as regression inputs.

## Milestones

Each phase ends with something runnable; the old podman setup stays untouched as the reference. Tick a step when it is done, and a milestone when all its steps are.

### v1.0: CLI with HTML reports, old numbers exactly

- [x] **M0 Skeleton**
    - [x] Cargo workspace with the core, git and cli crates
    - [x] Local check script (scripts/check.sh, no hosted CI) running `cargo test`, `clippy` and `fmt`
    - [x] wasm32 build check of `busfactor-rs-core`, so it stays free of native dependencies
- [x] **M1 Metric core**

    Done when `compute --legacy-json` reproduces all seven baseline runs (validation step 1).

    - [x] History model
    - [x] The four strategies
    - [x] Thresholds
    - [x] Aggregation levels
    - [x] Python 2.7 rounding
    - [x] Compat flags with the legacy expansion of duplicates
    - [x] Gitana repo\_data.json to History adapter
    - [x] Old JSON writer
- [x] **M2 Git extraction from a local repo**

    Done when validation step 2 passes for busfactor and pytest.

    - [x] gix walk for one ref, renames, deletions
    - [x] All branches and tags in the clone, with the refs of each change
    - [x] Raw identities and .mailmap text (D19)
    - [x] Confirm that Gitana's alias matching needs only names and emails
- [x] **M3 End-to-end CLI**

    Done when `analyze <url or path>` gives the baseline numbers for busfactor, pytest and django.

    - [x] Clone with `--depth`
    - [x] `.env` configuration
    - [x] Progress output
    - [x] django's truncated baseline accepted as an explained difference: its 135 files match exactly (see findings)
- [x] **M4 HTML report**

    Done when every number in the report matches the JSON output. Release v1.0.

    - [x] One self-contained file with plain SVG
    - [x] Views as plain JS modules that take result data, so v2 reuses them

### v1.1: fixed mode

- [x] **M5 Fixed mode**

    Done when `--mode fixed` runs end to end and every changed number is explained. Corrections and evaluation are in `docs/fixed-mode.md`, speed is in `docs/performance.md`.

    - [x] `--mode fixed` with the corrections listed under findings: files at the ref's tip with renames followed, commit order, `.mailmap` with one person per name, only authors as users
    - [x] One ref per run: HEAD by default, or a named ref
    - [x] Old-versus-new evaluation (validation step 3): the `evaluate` command, run on busfactor, pytest (all four metrics) and django
    - [x] Speed numbers (validation step 4): pytest at depth 500 takes 3.7 s instead of 15–20 minutes; django's full history 67 s
    - [x] Rounding: fixed mode rounds the decimal value (5.265 → 5.27); legacy mode keeps Python 2.7's rounding

### v2: local web server

- [x] **M6 WebAssembly and history file**

    Done when the core in a browser gives the same numbers as natively.

    - [x] `busfactor-rs-wasm` bindings: an `Analysis` class reads a history file once and returns the old tool's output files for any mode, metric, X and Y
    - [x] Versioned history file export: `export --history` writes every branch and tag, so one file serves both modes; `compute --history` reads it
    - [x] History file format: gzip-compressed JSON with a format name and version. Django's full history takes 2.9 MB (plain JSON 27 MB, binary 12.8 MB, binary + zstd 2.5 MB)
    - [x] Browser check in `scripts/check.sh`: headless Firefox gives byte-identical output files for busfactor, pytest and django (both modes, 4 metrics, 2 X/Y pairs). A recompute of django takes about 0.12 s in the browser, 0.08 s natively
- [x] **M7 serve**

    Done when the page of `serve` shows the same numbers as `compute`.

    - [x] Localhost only, no token: a plain URL. Requests whose Host is not 127.0.0.1 or localhost are refused, and requests that change anything must come from the page's own Origin
    - [x] Opens the default browser and loads a history file, or reads every branch and tag of a repository itself; the page can also open another history file from disk
    - [x] Recomputes live when the mode, the metric, X or Y change; removed users and the selection stay. In scripts/check.sh, headless Firefox steps through every mode and metric on the page, which must show the bus factor and file count of compute (pytest at depth 500)
- [x] **M8 Analyze from the page**

    Done when a repository entered on the page shows the same numbers as `compute`, and entering it again takes it from the cache.

    - [x] Enter a path or URL, with an optional ref and depth; serve without a repository starts with this form
    - [x] The server clones and extracts with progress shown: gix's current clone step (such as "decompressing 92.2MB"), then the commits read. Accepted risk: any user of the machine can make the server clone or read repositories as the user running it, until the container image (M10) isolates it
    - [x] Caches histories in memory while the server runs: a URL until "Read again", a local repository until its branches, tags or HEAD move. In scripts/check.sh the page enters pytest at depth 500 twice, and the second time must come from the cache
- [x] **M9 Drop WebAssembly**

    Done when the page of `serve` shows the same numbers as `compute`, computed by the server, and the build needs neither the wasm32 target for the UI nor wasm-bindgen-cli.

    - [x] `Analysis` (a history file, each mode's history resolved once) moves from `busfactor-rs-wasm` into `busfactor-rs-core` as a plain type, shared by `compute --history` and `serve`
    - [x] `serve` recomputes on the server: a compute request with history, mode, metric, X and Y returns the old tool's output files, computed off the async thread. The page still recomputes once per frame and ignores answers older than its latest request
    - [x] Opening a history file from disk uploads it to the server, which keeps it in the in-memory history cache
    - [x] Removed: `busfactor-rs-wasm` and its browser check, the CLI's `build.rs`, `scripts/build-wasm.sh`, the wasm package steps of `scripts/check.sh` and `'wasm-unsafe-eval'` in the CSP. The wasm32 build check of `busfactor-rs-core` stays, so the core stays free of native dependencies
    - [x] `scripts/serve-check.sh` (every mode and metric on the page against `compute`) is the browser check; D1, D11, the crate table, the architecture diagram and the README describe the server-side recompute
- [x] **M10 Container image** (optional)

    Done when the image, built locally from the repository, writes the same output as the native binary, and its serve page shows the native numbers in headless Firefox. Nothing is pushed to a registry.

    - [x] Containerfile: build stage with the pinned toolchain; runtime stage distroless cc, non-root, no shell, git or credentials. Repositories and output come in only as mounted folders
    - [x] serve --listen (default 127.0.0.1, warns when not loopback); serve also stops on SIGTERM. The image sets BUSFACTOR_PORT=8080 and listens on 0.0.0.0:8080 inside its own network; the README publishes it as -p 127.0.0.1:8080:8080 and says any host port works. The native default stays 8730
    - [x] Host and Origin checks no longer depend on the port: Host must name 127.0.0.1 or localhost, and a request that changes anything must have an Origin equal to http:// plus its own Host. Tests: a mapped host port is accepted, a page on another localhost port is refused
    - [x] The image prints http://127.0.0.1:8080/ and says to use the published host port instead when it is another one; the container cannot see its host port
    - [x] scripts/container-check.sh builds the image, compares the container's analyze output with the native one, and runs serve-check.sh against serve in the container, published on a host port other than 8080; README shows how to run it with podman and docker
- [x] **M11 Compose file**

    Done when podman-compose up builds the image and serves the page on the host address and port from .env, and a URL entered in the page is cloned into a sub-folder of the mounted clones folder and read from there again after a restart.

    - [x] compose.yaml (podman-compose, like the old setup): builds the image from the Containerfile, env_file .env, fixes listen address, port 8080, no-open and the clones folder in environment, publishes BUSFACTOR_HOST_ADDRESS:BUSFACTOR_HOST_PORT (default 127.0.0.1:8080), mounts BUSFACTOR_HOST_CLONES (default ./clones) at /clones. userns_mode keep-id:uid=65532,gid=65532 maps the user to the image's nonroot, so the clones are the user's
    - [x] .env.example lists every setting, only the three compose ones enabled; the local .env and ./clones are git-ignored
    - [x] serve --clones DIR (BUSFACTOR_CLONES): each URL is cloned into DIR/<URL without scheme and credentials>[@ref][+depthN]/<repo>, via a .partial- folder, and a later server reads that clone instead of cloning; Read again clones it anew. The page says when a kept clone was read. Without --clones, URLs still go to a temporary directory
    - [x] README: Run it with compose, as an alternative to the podman commands; --clones in the Options table

### v3 (optional)

- [ ] Line-level detail (D6)
- [ ] Filters (D9)
- [ ] A new versioned output format (D8)
- [ ] **M12 Re-discuss WebAssembly and GitHub Pages hosting** (optional)

    Done when D1 and D11 are discussed again and settled either way: kept as they are, or new milestones planned for a static page on GitHub Pages that recomputes in the browser.

    - [ ] A WebAssembly build of busfactor-rs-core for the browser. The wasm32 build check that M9 keeps leaves this open
    - [ ] Where the history comes from on GitHub Pages: a history file opened from disk, since browsers cannot clone from github.com without a CORS proxy. Also to re-discuss, nothing decided yet: cloning Git repositories in the browser through a CORS proxy, e.g. isomorphic-git's community CORS proxy (cors.isomorphic-git.org)

    Some inputs for discussion:
    isomorphic-git can run entirely in the browser for both remote and local Git
    repositories by swapping its abstract filesystem (fs) backend. For remote public
    repositories on GitHub Pages, isomorphic-git clones the repo into an in-memory
    virtual filesystem (lightning-fs), requiring a CORS proxy (like the public cors.
    isomorphic-git.org or a custom Cloudflare Worker) because GitHub's Git endpoints
    block direct browser requests. For local or private repositories, you can skip
    cloning and the CORS proxy entirely by connecting isomorphic-git to the browser's
    File System Access API (showDirectoryPicker) to read a local .git folder
    directlyoff the user's disk without any data leaving their machine. In both cases,
    isomorphic-git extracts the commits and file contents in JavaScript and passes them
    into your core Rust WebAssembly business logic.

## Sources

- [SOM-Research/busfactor](https://github.com/SOM-Research/busfactor): `bus_factor_metric.py`, `bus_factor_gui.py`, `tool.py`, `js/initIndex.js`
- [valeriocos/Gitana](https://github.com/valeriocos/Gitana): `exporters/json/json_exporter.py`, `util/file_util.py`
- [atlanmod/busfactor\_demo](https://github.com/atlanmod/busfactor_demo): evaluation folders with alias and exclusion files
- busfactor-ng repository: `old-busfactor-podman/` setup and the baseline runs, copied to the git-ignored `baselines/runs/`
