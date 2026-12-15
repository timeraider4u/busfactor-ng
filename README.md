# busfactor-ng
Modernize https://github.com/SOM-Research/busfactor

## What busfactor-rs is
`busfactor-rs` is a Rust rewrite of the old busfactor tool. It measures, per
file, directory, extension and repository, how knowledge is spread over the
developers of a git repository: who the primary experts are and how few people
would have to leave before a part of the code has no expert left (the bus
factor).

Unlike the old tool it needs no Python 2.7 GUI, no Gitana and no MySQL: it
reads the git history directly with gitoxide, from a local path or a clone of a
URL, and writes the old tool's JSON files plus one self-contained
`report.html`. `serve` opens the same report in the browser, where the
server recomputes the bus factor live as the mode, the metric, X or Y change,
and where other repositories can be entered for the server to clone and read. By default its numbers match the old tool's exactly;
`--mode fixed` corrects the old tool's quirks and analyzes one ref instead
(see [fixed mode](./docs/fixed-mode.md)).

The rewrite follows the [migration plan](./docs/migration-plan.md).

## Build busfactor-rs
Needs [rustup](https://rustup.rs); `rust-toolchain.toml` selects the stable
toolchain with `rustfmt`, `clippy` and the `wasm32-unknown-unknown` target
(only for the check that the core stays free of native dependencies).
```bash
cargo build --release          # binary: target/release/busfactor-rs
./scripts/check.sh             # fmt, clippy, tests, wasm32 build of the core, serve in Firefox
```

There is no hosted CI: run `./scripts/check.sh` before every commit.
The parity tests also compare against the git-ignored baselines in
`baselines/`: `runs/`, copied from the old setup's `old-busfactor-podman/output/`
so that a new podman run cannot overwrite them, and `repos/`, made by
`scripts/baseline-repos.sh`. Missing ones are skipped and listed at the end of
`check.sh`; `BUSFACTOR_REQUIRE_BASELINES=1 ./scripts/check.sh` fails on them
instead. The last step uses headless Firefox: the page of `serve`, stepping
through all modes and metrics with its own controls, must show the bus factor
and file count that `compute` writes, for pytest at depth 500 (this
repository without the pytest mirror): once from a history file, and once
entered in the page's form, where the second request must come from the
server's cache. It is skipped, and listed, without Firefox. For other
repositories:
```bash
busfactor-rs export --history django.json.gz path/to/django.git
./scripts/serve-check.sh django.json.gz
```

Crates live in `crates/`: `busfactor-rs-core` (metric core, no I/O,
WebAssembly-safe), `busfactor-rs-git` (git history extraction) and
`busfactor-rs-cli` (the `busfactor-rs` binary).

## Run busfactor-rs
```bash
# Clone a URL into a temporary directory and analyze its default branch
busfactor-rs analyze -o out/ https://github.com/pytest-dev/pytest.git
# Same depth and branch as the old tool's pytest baseline, weighted metric
busfactor-rs analyze -o out/ --depth 500 --ref origin/9.2.x \
    --metric weighted-distinct-changes https://github.com/pytest-dev/pytest.git
# A local repository, read in place, with the old tool's quirks corrected
busfactor-rs --mode fixed analyze -o out/ path/to/repo
# Open the result
xdg-open out/report.html
# Or explore it live in the browser: change mode, metric, X and Y, or open
# another history file, which the page sends to the server
busfactor-rs serve path/to/repo
busfactor-rs serve --history django.json.gz
# Or start empty and enter repositories in the page
busfactor-rs serve
```

`serve` listens on `127.0.0.1` only, under a plain URL without a token. It
answers only requests whose `Host` is `127.0.0.1` or `localhost` at its
port (against DNS rebinding), and refuses requests that could change
something unless they come from its own page's origin. Other users of the
same machine can still open the page, and since they can send any origin,
they can also make the server clone a URL with your git credentials and SSH
keys, or read any repository your account can read. The server keeps every
history it read in memory until it stops: a URL is read again only on
"Read again", a local repository when its branches, tags or `HEAD` moved.

### Commands
| Command | Reads | Writes |
| --- | --- | --- |
| `analyze <URL_OR_PATH> -o DIR` | a git repository | the old tool's JSON files and `report.html` in DIR |
| `compute --history FILE -o DIR` | a history file of `export --history` | the same as `analyze` |
| `compute --legacy-json FILE -o DIR` | Gitana's `repo_data.json` | the same as `analyze` |
| `report DIR [-o FILE]` | a directory of the old tool's JSON files, such as its own output | `report.html` (default: in DIR) |
| `export <URL_OR_PATH> --history FILE` | a git repository | its history file: every branch and tag, so it serves both modes; gzip-compressed JSON |
| `export <URL_OR_PATH> --legacy-json FILE` | a git repository | its history as Gitana's `repo_data.json` |
| `serve [<URL_OR_PATH>]` or `serve --history FILE` | a git repository (every branch and tag), a history file, or nothing | nothing: serves a page on `http://127.0.0.1:8730/` that shows the bus factor, recomputed by the server as the page's settings change, and reads further repositories and history files entered there; Ctrl+C stops it |
| `evaluate <URL_OR_PATH>` | a git repository | Markdown on stdout: what each fixed-mode correction changes |

The JSON files keep the old tool's names and format: `files.json`,
`dirs.json`, `exts.json`, `user_relevance.json`, `extension_relevance.json`,
`project_info.json` and `.references.json`.

### Options
| Option | Environment variable | Default | Meaning |
| --- | --- | --- | --- |
| `--mode legacy\|fixed` | `BUSFACTOR_MODE` | `legacy` | `legacy` gives the old tool's numbers exactly; `fixed` corrects its quirks and reads one ref ([fixed mode](./docs/fixed-mode.md)). For `serve`, like `--metric`, `-x` and `-y`: the page's initial setting |
| `--metric M` | `BUSFACTOR_METRIC` | `last-change` | How changes turn into knowledge: `last-change`, `multiple-changes`, `distinct-changes` or `weighted-distinct-changes` |
| `-x, --primary X` | `BUSFACTOR_X` | 1/D | Share (0–1) an author needs to be a primary expert; D is the number of authors of the file, directory or extension |
| `-y, --secondary Y` | `BUSFACTOR_Y` | `0.5` | Share (0–1) of the primary experts' mean an author needs to be in the bus factor |
| `-o, --output DIR` | `BUSFACTOR_OUTPUT` | – | Output directory, created if missing |
| `<URL_OR_PATH>` | `BUSFACTOR_REPO` | – | `https://`, `ssh://` or `file://` URL to clone, or a local repository read in place |
| `--ref REF` | `BUSFACTOR_REF` | legacy: `origin/HEAD`'s target; fixed: `HEAD` | Ref to analyze. Legacy takes a remote-tracking branch (`origin/main`) or a tag, and reads all branches and tags as the old tool did. Fixed takes any revision. Cloning with `--ref origin/<branch>` fetches only that branch |
| `--depth N` | `BUSFACTOR_DEPTH` | full history | Clone only N commits per ref (URLs only) |
| `--clone-dir DIR` | `BUSFACTOR_CLONE_DIR` | a temporary directory | Keep the clone in this new directory |
| `--history FILE` | `BUSFACTOR_HISTORY` | – | `compute` and `serve`: the history file to read (gzip or plain JSON); `export`: the file to write |
| `--legacy-json FILE` | `BUSFACTOR_LEGACY_JSON` | – | `compute`: Gitana's file to read; `export`: the file to write |
| `--port PORT` | `BUSFACTOR_PORT` | `8730` | `serve`: port on `127.0.0.1`; `0` picks a free one |
| `--no-open` | `BUSFACTOR_NO_OPEN` | off | `serve`: do not open the page in the default browser |
| `--examples N` | – | `3` | `evaluate`: changed results listed per step and level |
| `--env-file FILE` | `BUSFACTOR_ENV_FILE` | `./.env` if present | Read settings from this file |
| `-q, --quiet` | – | off | Print only errors (no progress) |

Settings can also go in a `.env` file of `BUSFACTOR_*` lines. The command
line wins over the environment, the environment over `.env`:
```bash
# .env
BUSFACTOR_MODE=fixed
BUSFACTOR_METRIC=distinct-changes
BUSFACTOR_OUTPUT=out
```

`busfactor-rs --help` and `busfactor-rs <command> --help` show the same
options.

## Old tools
Checked out next to the code for reference (git-ignored, clone them yourself):

| Directory | Repository | Used for |
| --- | --- | --- |
| `busfactor/` | https://github.com/SOM-Research/busfactor | the metric (`bus_factor_metric.py`), GUI and viewer |
| `Gitana/` | https://github.com/valeriocos/Gitana | git import into MySQL and the `repo_data.json` export |
| `busfactor_demo/` | https://github.com/atlanmod/busfactor_demo | older demo with evaluation results |

### How-to run old busfactor GUI tool inside podman (on Linux Mint)
Running the old `python 2.7` GUI tool from https://github.com/SOM-Research/busfactor.git
```bash
cd ./old-busfactor-podman
./start.sh
```

- Using Podman under `Linux Mint 22 Zena`.
- As `Busfactor` uses an old `python 2.7` GUI framework, wee need to pass `X11` socket
into Podman container.

What podman compose stack will do:
1. `podman-compose` will clone git repository configured in [.env file](./old-busfactor-podman/.env) into Docker volume
1. `podman-compose` will then import git repository with the help of `Gitana` and [gitana_extract.py](./old-busfactor-podman/gitana_extract.py) python script into a MySQL/MariaDB database
1. `Gitana` will then then extract a temporary JSON file.
1. `Busfactor GUI` will then be started
1. Select JSON file in GUI window/dialog, e.g., `/shared/repo_data.json`
1. Leave the values as-is
1. Click `Execute` button
1. It should open an `index.html` page inside a `Chromium` web-browser
1. Log outputs should be:
    ```
    ...
    2026-11-17T02:03:34.817801Z 0 [Note] mysqld: ready for connections.
    Version: '5.7.44'  socket: '/var/run/mysqld/mysqld.sock'  port: 3306  MySQL Community Server (GPL)
    podman start -a busfactor_cloner
    [cloner]    | [*] Cleaning up previous workspace directories...
    [cloner]    | [*] Using shallow clone depth: 500
    [cloner]    | [*] Cloning branch '9.2.x' of https://github.com/pytest-dev/pytest.git...
    Cloning into '/workspace/repo.tmp'...
    podman start -a busfactor_gitana
    [gitana]    | [*] Waiting for git clone to finish...
    podman start -a busfactor_gui
    [cloner]    | [*] Moving completed clone to /workspace/repo...
    [cloner]    | [+] Repository cloned successfully.
    exit code: 0
    /usr/local/lib/python2.7/site-packages/BeautifulSoup.py:114: UserWarning: You are using a very old release of Beautiful Soup, last updated in 2011. If you installed the 'beautifulsoup' package through pip, you should know the 'beautifulsoup' package name is about to be reclaimed by a more recent version of Beautiful Soup which is incompatible with this version.

    This will happen at some point after January 1, 2021.

    If you just started this project, this is easy to fix. Install the 'beautifulsoup4' package instead of 'beautifulsoup' and start using Beautiful Soup 4.

    If this is an existing project that depends on Beautiful Soup 3, the project maintainer (potentially you) needs to start the process of migrating to Beautiful Soup 4. This should be a relatively easy part of the Python 3 migration.

    """)
    [gitana]    | [*] Verified branch/reference 'origin/9.2.x' exists in /workspace/repo.
    [gitana]    | [*] Waiting for MySQL database 'db' to become reachable...
    2026-11-17T02:03:45.324279Z 3 [Note] Got an error reading communication packets
    [gitana]    | [*] Connecting to MySQL (10.89.3.88) and initializing Gitana database...
    [gitana]    | [*] Importing Git repository data into MySQL (total commits in repo: 4270)...
    [gitana]    | [*] Import progress: 23/4270 commits (0.5%) | 4.6 commits/s | ETA ~15m 25s
    [gitana]    | [*] Import progress: 35/4270 commits (0.8%) | 3.5 commits/s | ETA ~20m 12s
    ...
    [gitana]    | [*] Exporting JSON for branch 'origin/9.2.x' to /shared/pytest/repo_data.json...
    [gitana]    | [+] Gitana extraction finished successfully (50515062 bytes).
    exit code: 0
    127.0.0.1 - - [17/Nov/2026 02:53:55] "GET /index.html HTTP/1.1" 200 -
    ...
    127.0.0.1 - - [17/Nov/2026 02:53:56] "GET /data/extension_relevance.json HTTP/1.1" 200 -
    [busfactor] | Starting server...
    [busfactor] | Shutting down server...
    [busfactor] | [*] Waiting for /shared/pytest/repo_data.json...
    [busfactor] | [*] Starting Bus Factor Analyzer GUI (select /shared/pytest/repo_data.json inside the tool)...
    [busfactor] | [+] Exported 6 analysis JSON files to ./output/pytest/
    [busfactor] | [+] Exported standalone HTML viewer to ./output/pytest/html/index.html
    exit code: 0
    ...
    ```
1. You can find exported JSON files and HTML report inside `output` sub-directories.

#### Screenshots
The old tool's Python 2.7 GUI, started by `./start.sh` inside podman: select the
`repo_data.json` that Gitana exported, set the primary developer knowledge
(`1/D` by default), the secondary developer knowledge proportion, the detail
level and the metric (last change, multiple changes, distinct changes or
weighted distinct changes), then click `Execute`:

![Old busfactor GUI](./docs/old-busfactor-gui.png)

The report that busfactor then opens in a new Chromium tab: a summary of the
developers and file extensions, the bus factor, the relevance of each
developer, and the branches, tags and directories below:

![Old busfactor report](./docs/old-report.png)

#### Run it on pytest-dev/pytest
Use settings from `old-busfactor-podman/.env.pytest`, e.g.,: 
```bash
cd ./old-busfactor-podman
cp .env.pytest .env
./stop.sh
./start.sh
```

#### Run it on django/django
Use settings from `old-busfactor-podman/.env.django`, e.g.,: 
```bash
cd ./old-busfactor-podman
cp .env.django .env
./stop.sh
./start.sh
```

### Stop old busfactor GUI tool
```bash
cd ./old-busfactor-podman
./stop.sh
```
