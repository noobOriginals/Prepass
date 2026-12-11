# Prepass — R-phase 1 (C1 fix) review record

**Date:** 2026-12-11 · **Unit reviewed:** R-phase 1 of `docs/plans/2026-12-review-remediation.md` (uncommitted tree at HEAD `3a90efc`)
**Reviewer:** fresh-context reviewer agent (D-007 loop — reports only, never edits); lead integrated.
**Scope:** the C1 fix — `apps/worker/src/safepath.rs` (new guarded-write module), the per-run staging isolation in `runner.rs`/`compile.rs`/`seccomp.rs`/`docker.rs`/`generation.rs`/`check.rs`, 20 new pin tests (`tests/symlink_staging.rs` + unit pins), SECURITY.md §1.2/§6 updates.

> The finding IDs below (M-NEW-1, L-NEW-2…L-NEW-4) are the stable handles
> used by the `docs/PROGRESS.md` fix queue. They are NEW findings surfaced by
> this review, distinct from the 2026-12-full-code-review IDs. L-NEW-3 was
> fixed in the R-phase 1 RECORD commit itself (tracker drift); the other three
> enter the queue open.

---

## Verdict

**GOOD — ship it.** The C1 attack class is closed with the review's full
4-point fix (guarded writes, resets, per-run isolation, run-root mode); all 5
plan acceptance criteria verified (not just ticked); all gates green on the
reviewer's own re-runs. No C or H findings. The findings below are follow-ups:
M-NEW-1 is an availability/documentation side-effect of the new watchdog
semantics (it does not weaken C1 closure); the Ls are a wrong code comment, a
stale tracker line (fixed in-record), and a pre-existing out-of-scope write
site. Per D-010, none are silenced — they are queued.

## Findings

### M-NEW-1 — Per-run disk watchdog dropped the per-job total cap (MEDIUM, availability)

**Where:** `apps/worker/src/docker.rs` (watchdog polls the container's own run
dir) + `docs/SECURITY.md` §6.

Before R-phase 1 the watchdog polled the *shared run root*, bounding a job's
total staging usage at `SANDBOX_DISK_MAX_MB` (256 MB). Now each run dir is
capped *individually* and finished run dirs persist until job end (`Drop`),
with no job-wide total. Worst case per job ≈ (1 compile + N runs + M evals) ×
256 MB: with `MAX_SUBTASKS = 100` a submission job reaches ~51 GB theoretical
(one source runs under every subtask; 256 MB in a 10 s limit needs only
~25 MB/s), and a generation job (50 seeds × up to 6 runs) ~76 GB. A malicious
author can therefore multiply staging-disk consumption ~100× vs pre-fix — an
availability vector (disk exhaustion hits the whole compose stack) introduced
by this unit. §6 described the mechanism but not the multiplicative worst
case; DEPLOY.md's operator guidance still implies 256 MB is the staging bound.

**Disposition (per the reviewer):** (a) one-sentence worst-case note in §6 —
**landed in the R-phase 1 commit**; (b) follow-up queue item — the simplest fix
is removing each run dir after its results are read back (nothing reads a run
dir after classification, except the generation pipeline's post-run reads —
lifecycle care needed across the three pipelines), or a job-wide budget;
(c) if the per-run-only design is accepted as-is, that is a DECISIONS.md entry
with the numbers (D-010: never silence). **Queued open.**

### L-NEW-2 — `chown_sandbox` doc comment states a false safety property (LOW)

**Where:** `apps/worker/src/safepath.rs:107-109`.

The comment claims "`chown(2)` does NOT follow symlinks (the link itself is
retargeted)". Backwards: `chown(2)` **follows** symlinks (retargets the
target); `lchown(2)` is the non-following variant. No current failure mode —
both call sites chown freshly created *real* dirs, and the guards make a
symlink at those points impossible under the threat model. But a
security-critical primitive carrying a wrong safety argument will mislead the
next caller. **Fix:** switch to `libc::lchown` (makes the comment true,
strictly safer) or correct the comment. **Queued open.**

### L-NEW-3 — PROGRESS.md "Last full gate run" line was stale (LOW — fixed in-record)

**Where:** `docs/PROGRESS.md` Current state.

The line still cited phase 34. AGENTS.md §6 requires the tracker to agree with
the plan. **Fixed in the R-phase 1 RECORD commit** (line updated to the R-phase
1 gate results, annotating which gates were re-run).

### L-NEW-4 — Heartbeat write is unguarded (LOW, pre-existing — triage)

**Where:** `apps/worker/src/queue.rs:1110` — `std::fs::write(&config.heartbeat_file, …)`
follows symlinks.

NOT a run/staging write (fixed config path; container-private in production),
so C1's scope does not cover it and R-phase 1 did not touch it. On a multi-user
host-run worker with the default `/tmp/prepass-worker-heartbeat`, a local user
could plant a link — but content is an epoch-seconds string and the write runs
as the worker's own uid, so exploitability is low. Related to (but distinct
from) full-review L16. **Fix direction:** a guarded write or `O_NOFOLLOW`
would close it cheaply. **Queued open (triage: fix-now vs won't-fix).**

## Acceptance-criteria coverage (reviewer-verified)

| AC (plan Phase 1) | Pinned by | Verification |
|---|---|---|
| 1. Pins at **each** staging write site (no-follow + Staging + target untouched) | 17 unit pins (`safepath::tests` 8, `runner::tests` 8, `seccomp::tests` 1) | All call the **real** staging functions; assert the Staging class (two also `!is_transient()`), host-target survival, link survival; `stage_inputs_*` covers the exact C1 sites (stdin `input.txt`; files-mode symlinked dir **and** file) |
| 2. Cross-position: plant during subtask *i*, *i+1* still correct | `tests/symlink_staging.rs::cross_position_symlink_attack_cannot_corrupt_later_subtasks` | Real sandbox, end-to-end; the attack source runs the full original chain from inside the container; subtask 1 is files-mode (the content-control vector); reviewer re-ran with `--nocapture --test-threads=1`: genuine ~5.5 s run, no skip |
| 3. Author-alone pipeline through `execute_subtask` | BOTH vectors: `author_alone_malicious_reference_solution_cannot_corrupt_staging` (real `check::process_statement_validation`) + `author_alone_malicious_generator_cannot_corrupt_staging` (real `generation::process_generation`, 2 seeds) | Exceeds the AC ("at least one"); all 4 `execute_subtask` callers go through guarded staging |
| 4. `make test-judging` + `make check` green | — | Reviewer re-ran both (below) |
| 5. SECURITY.md §1.2 write-side inventory | §1.2 restructured (read-side + write-side separated, over-claim fixed) | Diffed against the reviewer's own enumeration — every staging write site listed with guard + pin; no over-claim found |

## Gate results (reviewer's own runs)

- `make lint` — exit 0 (fmt + clippy `-D warnings` clean).
- `make test-judging` — exit 0: **160 passed / 0 failed** (140 pre-existing +
  20 new; the 3 integration tests proven to RUN, not skip, via `--nocapture`).
  Post-run: no leaked `prepass-*` containers, no leftover staging dirs.
- `make check` — exit 0: rust **595 passed / 0 failed**, web **177/177**,
  svelte-check 0 errors 0 warnings. (e2e/smoke/audit not re-run this unit.)

## Completeness enumeration (the evidence for inventory completeness)

Every production filesystem-mutating call in `apps/worker/src/`:

**Guarded via `safepath`** — `StagingGuard::new` (run-root create + 0700);
`prepare_and_compile` (compile-dir init + source/extras + `compiled/`);
`execute_subtask` (run-dir init + payload handover + `stage_inputs` +
`output/`); `run_custom_evaluator` (eval-dir init + submission/expected trees +
capture/produced/expected copies + `evaluator.py`); `seccomp::ensure_profile`;
`generation::run_generator_seed` (per-seed dir + machinery copies).

**Reads** (Phase 34/9, unchanged or extended): `read_capped`,
`collect_files`/`visit`, `read_bounded_text`, `.compiler_stderr`,
`.peakmem`/`.etime` readers, `dir_size_bytes` (lstat-based), new
`collect_artifacts` (symlink skip, 64 MiB caps; rel paths come from
`strip_prefix` of walked entries, so `..`/absolute escape is structurally
impossible; input/expected paths are API-validated).

**Unguarded but safe-by-construction / out-of-staging:** `StagingGuard::drop`
(raw `remove_dir_all` of the run root — the root can never be a symlink:
creation refuses symlinked components, 0700 worker-owned, never mounted; std
unlinks interior symlinks as links — reviewer verified empirically on macOS);
`queue.rs` heartbeat write (L-NEW-4); no fs mutations in `staging.rs`,
`config.rs`, `main.rs`, `runtime.rs`, `scoring.rs`, `db.rs`, `models.rs`.

**Conclusion: there is no worker write into a run/staging dir that bypasses
`safepath`.** The §1.2 write-side inventory is complete.

## Notes for future agents

- The 0777 chown-fallback applies ONLY when the worker cannot chown (host-run
  non-root, e.g. macOS dev); production (root worker container) gets the tight
  chown+0700 tree. A staging dir under a symlinked ancestor is now **refused**
  (fail-closed — that is the C1 surface); the defaults (`./var/staging`,
  `/data/staging`) are unaffected.
- Judging tests skip silently when `PREPASS_RUN_DOCKER_TESTS` is unset (an
  early `return` prints `ok`) — use `--nocapture` when proof a docker test
  actually ran is needed.
- Horizontal-scaling edge (pre-existing, unchanged in character): two workers
  on the same job share the staging dir name; the new per-run reset can delete
  the other worker's staged files mid-run — the documented self-healing race
  class (DEPLOY.md §"Horizontal scaling").