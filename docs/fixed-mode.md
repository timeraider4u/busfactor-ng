# Fixed mode

`busfactor-rs --mode fixed` corrects the old tool's quirks that change
numbers, and analyzes one ref. `--mode legacy`, the default, keeps the old
tool's numbers exactly. The quirks themselves are the findings in the
[migration plan](./migration-plan.md#what-the-old-tool-really-does).

```bash
busfactor-rs --mode fixed analyze -o out/ https://github.com/pytest-dev/pytest.git
busfactor-rs --mode fixed analyze -o out/ --ref v8.0.0 path/to/pytest
BUSFACTOR_MODE=fixed busfactor-rs analyze ...   # or in .env
```

## What fixed mode changes

| Legacy behaviour | Fixed mode |
| --- | --- |
| All branches and tags are read; each change counts once per ref that contains it | One ref is read: `--ref`, or `HEAD` (a clone's default branch). Each change counts once |
| Files are those changed in the ref's history, minus files whose newest change only removed lines, files ever renamed away and paths git quotes (non-ASCII) | Files are exactly those in the tree at the ref's tip, non-ASCII paths included |
| A rename starts a chain that Gitana merges with every file renamed into it | A file's history follows renames back from its tip path, like `git log --follow`; it starts where its path was added |
| The newest change is the one with the newest author date | The newest change is the newest commit in the ref by committer time: a rebased or backported commit keeps its old author date. Like Gitana, and like `git log --full-history`, every non-merge commit that changed the path counts, also one on a side branch whose edit the merge discarded |
| With `--depth`, files untouched within the depth are missing | They are listed with no bus factor; the report shows them grey, "no change in the history read". The shallow boundary's whole-tree add is not counted, in both modes |
| The export stops at the first file whose history holds a commit without author or committer email (legacy mode warns when it reproduces this) | No stop |
| One person per email (case-insensitive), named as first seen; committers are users too | `.mailmap` applies, then one person per name, as `git shortlog` counts; only authors are users |
| A leading run of changes by an empty author name is dropped from the two distinct strategies | It counts like any other run |
| `extension_relevance.json` counts raw extensions, `exts.json` lowercased ones | Both lowercase |
| Python 2.7 rounding of the exact binary value: 5.265 → 5.26 | Decimal rounding of the shortest decimal that reads back as the value, half away from zero: 5.265 → 5.27 |
| The project is always called `target_repo` | The repository's name: the local directory, or the URL's last segment |

Both modes order tied results by name and give an empty bus factor where no
author reaches a fixed X. The output files keep their names and format.

## Old versus new (validation step 3)

`busfactor-rs evaluate` starts from legacy mode and applies the corrections
one at a time, in the order of the tables below. Flags 1–6 change only the
metric, on Gitana's history. Step 7 then swaps that history for git's, covering
the first six rows of the table above. Each cell counts the results that
change at that step: changed entries, `+` added, `−` removed. `--examples N`
lists the changed entries themselves.

```bash
busfactor-rs evaluate --ref origin/9.2.x --depth 500 --metric last-change \
    file://$PWD/old-busfactor-podman/repos/pytest.git
```

The runs below used the baseline repositories and settings
(`scripts/baseline-repos.sh`; depth 500 except busfactor; X = 1/D, Y = 0.5),
on 2026-12-15.

### busfactor (last change, 34 files)

| Step | files | dirs | exts | users | top exts | ref |
| --- | --- | --- | --- | --- | --- | --- |
| Legacy mode | 34 | 10 | 13 | 5 | 3 | 1 |
| 1. Each change counts once | – | – | – | – | – | – |
| 2. Only authors are users | – | – | – | −2 | – | – |
| 3. Leading empty name counts | – | – | – | – | – | – |
| 4. Lowercased extension relevance | – | – | – | – | – | – |
| 5. Decimal rounding | – | – | – | – | – | – |
| 6. `.mailmap`, one person per name | 1 changed | 1 changed | 1 changed | 1 changed, +1 | – | 1 changed |
| 7. Git's history | – | – | – | – | – | – |

Step 2 drops the committers "GitHub" and "valerio". In step 6, "valerio" and
"valeriocos" share an email but not a name, and the repository has no
`.mailmap`, so they become two people: `license.txt` passes to "valerio".

### pytest (563 files in legacy mode, 640 in fixed mode)

| Step | last change | multiple changes | distinct changes | weighted distinct |
| --- | --- | --- | --- | --- |
| 1. Each change counts once | – | 345 files, 75 dirs, 10 exts, 157 users | – | – |
| 2. Only authors are users | −3 users | −3 users | −3 users | −3 users |
| 3. Leading empty name counts | – | – | – | – |
| 4. Lowercased extension relevance | – | – | – | – |
| 5. Decimal rounding | – | 1 ext, 1 user | 1 file, 1 dir, 1 ext, 11 users | 1 dir |
| 6. `.mailmap`, one person per name | 102 files, 8 dirs, 4 exts | 125 files, 14 dirs, 4 exts | 144 files, 19 dirs, 5 exts | 153 files, 17 dirs, 5 exts |
| 7. Git's history | 8 files changed, +152, −75; 20 dirs | 13 files changed, +152, −75; 18 dirs | 57 files changed, +152, −75; 25 dirs | 92 files changed, +152, −75; 27 dirs |

The ref level changes in every step that changes a file. The causes, by step:

1. Duplicates per ref inflate "multiple changes" only. The two distinct
   strategies are unaffected because the copies sit next to each other.
   Example: `.github/dependabot.yml` goes from Ashish Kurmi 70.59% to three
   people at 33.33%.
2. "Fredrik", "GitHub" and "Milan Lesnek" only committed.
3. No commit has an empty author name.
5. Rounding changes bus factor membership where a threshold lands on .xx5. In
   `testing/test_debugging.py` (distinct changes, 19 runs) the threshold is
   5.265: Python 2.7 rounds it to 5.26 and keeps nine authors at 5.26%;
   decimal rounding gives 5.27 and drops them.
6. pytest's `.mailmap` joins names: "Florian Bruhin" becomes "Freya Bruhin",
   "ron" becomes "Ronald Eddy Jr", "ericluoliu" becomes "Eric Liu". 16
   names are added and 1 removed in the user list.
7. Of the 152 added files, 144 have no change within the depth (no bus
   factor). The other 8 had a newest change that only removed lines, such as
   `src/_pytest/recwarn.py`. The 75 removed files no longer exist at the tip;
   65 are `changelog/` entries. Gitana kept them because it did not see their
   deletion: it lay beyond the depth, or it was committed in the same second
   as the file's addition (`changelog/14122.deprecation.rst`), and Gitana
   drops a file only when its deletion is strictly newer. The changed files
   follow commit order: `CONTRIBUTING.rst` was last committed by Ronny
   Pfannschmidt, a rebased commit authored before atiqur rahman's.

### django (last change, 139 files in legacy mode, 6,943 in fixed mode)

| Step | files | dirs | exts | users | top exts | ref |
| --- | --- | --- | --- | --- | --- | --- |
| Legacy mode | 139 | 96 | 8 | 58 | 3 | 1 |
| 1. Each change counts once | – | – | – | – | – | – |
| 2. Only authors are users | – | – | – | −1 | – | – |
| 3. Leading empty name counts | – | – | – | – | – | – |
| 4. Lowercased extension relevance | – | – | – | – | – | – |
| 5. Decimal rounding | – | – | – | – | – | – |
| 6. `.mailmap`, one person per name | 4 changed | 9 changed | 1 changed | 1 changed, +1 | – | 1 changed |
| 7. Git's history | 6 changed, +6,804 | 64 changed, +405 | 5 changed, +12 | 44 changed, +36 | 1 changed, +2, −2 | 1 changed |

Legacy mode reproduces Gitana's export stopping after 139 files (commit
`9ad5d0a` has no author email). Fixed mode reads all 6,943 files at the tip;
6,064 of them have no change within depth 500. The 6 changed files follow
commit order on `stable/5.2.x`, where backports are committed long after they
were authored. Example: `django/db/backends/postgresql/compiler.py` passes
from Simon Charette to Jacob Walls, whose backport was authored in October
2025 but committed in February 2026.

## Speed (validation step 4)

Release build, cloned from the local mirrors over `file://` (no network), on a
16-thread Linux machine, 2026-12-15. The old podman pipeline took about 15–20
minutes for pytest at depth 500.

| Run | Legacy | Fixed |
| --- | --- | --- |
| busfactor, full history (18 commits) | 0.2 s | 0.2 s |
| pytest, depth 500 | 3.7 s | 3.7 s |
| django, depth 500 | 1.4 s | 1.4 s |
| pytest, full history | 11.2 s (0 files: Gitana's stop) | 10.6 s |
| django, full history (33,716 commits) | – | 66.5 s, 460 MB |

Almost all of the time goes to tree diffs while reading commits, which run on
one thread.
