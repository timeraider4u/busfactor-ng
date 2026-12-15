# Performance

How long busfactor-rs takes, against the old podman pipeline (validation step 4
of the [migration plan](./migration-plan.md#validation-against-the-baseline-runs)).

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

## Old and new, both in podman

The same pytest run as the old pipeline's baseline (`origin/9.2.x`, depth 500,
legacy mode, cloned from GitHub, JSON files and HTML report), with the
`busfactor-rs` image of the `Containerfile`, on the same machine, 2026-12-15:

```bash
podman run --rm --userns=keep-id:uid=65532,gid=65532 -v "$PWD/out:/out:z" busfactor-rs \
    --mode legacy analyze --ref origin/9.2.x --depth 500 -o /out \
    https://github.com/pytest-dev/pytest.git
```

| Step | Old pipeline (Gitana + MySQL 5.7) | busfactor-rs |
| --- | --- | --- |
| Clone from GitHub | in the total | 7.3 s |
| Read the history | Gitana imports into MySQL at about 4 commits/s (4,270 commits), then exports a 49 MB JSON file | 4,366 commits on 16 refs in 3.0 s, in memory |
| Bus factor and report | in the total | well under 1 s |
| **Total** | **about 15–20 minutes** | **10.5 s**, 48 MB peak memory |

About 70% of the new run is the network clone; from the local mirror it takes
3.7 s (table above). The branch has moved since the old run (commit
`953362a`, 2026-11-17), so this run reports 562 files instead of 563; on the
same commit both give the same numbers
(`crates/busfactor-rs-cli/tests/parity.rs`).
