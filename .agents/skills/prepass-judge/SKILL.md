---
name: prepass-judge
description: Use when touching the judge worker, scoring/verdicts, the sandbox, languages, or the job queue — pipeline model, timing/memory rules, language registry, adding a language, test commands.
---

# Prepass — judging engine

Operational map for `apps/worker` (crate `prepass-worker`), scoring semantics,
and the sandbox. The product-level spec is `docs/PLAN.md` §5 (scoring) — read
it first; this skill is the how-to.

## Pipeline model

1. API enqueues a judge job → Redis `prepass:judge` (payload carries `attempt`).
2. Worker moves it to `prepass:judge:processing` (BLMOVE/BRPOPLPUSH); acks with
   `LREM` on completion.
3. Per subtask: compile (if needed) → run in a fresh Docker sandbox → capture
   stdout/files, wall time, peak memory → compare against expected output.
4. Results persisted (`subtask_results`, `judge_runs`); aggregate score over
   **hidden subtasks only** (the example is excluded).
5. Startup recovery requeues processing-list jobs while `attempt < max`
   (default 3), else fails with a reason. `WORKER_CONCURRENCY` (default 1)
   bounds parallelism; graceful drain on shutdown.

## Scoring rules (`docs/PLAN.md` §5 is canonical)

- Output comparison: exact · numeric tolerance · unordered lines · file diff ·
  custom evaluator (contract: `docs/EVALUATORS.md`; returns JSON
  `{score, reason}`).
- Time curve: ≤ `time_target_ms` → 1.0; target..limit → linear decay
  1.0→0.25; beyond limit → killed → 0.0.
- Kill deadline = `time_limit_ms + JUDGE_KILL_GRACE_MS` (default 1000ms, env).
  Container time > limit is classified `time_limit_exceeded` even when not killed.
- Memory hard gate: peak > `memory_limit_mb` → terminate → 0.0, verdict
  `memory_limit_exceeded`.
- I/O modes: stdin/stdout and file-based (`files`), per statement `io_mode`.

## Sandbox (defense inventory)

Pinned base images per language · `--network none` · cpu/mem/pids limits ·
read-only rootfs · tmpfs workdir · non-root user · seccomp profile (graceful
daemon fallback) · `--ulimit fsize` + `core=0` · staging disk watchdog (default
256 MB cap, kill on exceed) · `SANDBOX_RUNTIME=runc|runsc` — the worker probes
at startup and **fails fast with install guidance when runsc is missing; never
a silent fallback**. Timing can differ under runsc (note in `docs/DEPLOY.md`);
peak-memory/OOM scoring verified on both runtimes (phase 9).
**Untrusted code never runs outside the sandbox — on the API host or anywhere
else** (AGENTS.md §1/§6).

## Language registry (data-driven)

Each language = { digest-pinned image, file extension, compile cmd, run cmd,
binary name } in the worker registry. Current: Python, C++, Java, Rust
(`rustc -O` on `rust:1-alpine`), C (`gcc -O2 -std=c11` on the pinned `gcc:14`
image), Go (staged minimal `go.mod` + `go build` on pinned `golang:*-alpine`).

**Adding a language** (phase 12 checklist):
1. Additive migration extending the `language` enum.
2. Worker registry entry + pipeline.
3. Digest-pinned image; propagate the pin to: worker defaults, Makefile,
   compose, the `.env.example`s, and the `docs/DEPLOY.md` pin table.
4. API upload extension map + validation + DTOs.
5. Frontend language select + submit extension check.
6. Curation auto-check parity.
7. Per-language judging tests (trivial → 100%, compile failure → `compile_error`).

## Key files

- `apps/worker/src/runner.rs` — per-subtask run loop
- `apps/worker/src/compile.rs`, `apps/worker/src/docker.rs` — compile + sandbox invocation
- `apps/worker/src/generation.rs` — sandboxed test generation (phase 23)
- `apps/worker/src/check.rs` — curation auto-check (runs reference solutions)
- Judging/containment/timing/queue tests under `apps/worker/tests/`
- Authz + leak-scan patterns: `apps/api/tests/phase34_authz.rs`, `phase34_leaks.rs`

## Testing

- `make test-judging` — the full judging/containment suite (Docker required).
- Targeted timing/queue proofs: `PREPASS_RUN_DOCKER_TESTS=1 cargo test
  -p prepass-worker --test timing --test queue_recovery -- --nocapture`
  (raw commands are acceptable for targeted proofs — the make target remains
  the entry point for suites).

## Gotchas

- OrbStack bind-mount wedge → `prepass-dev` skill (gotchas).
- Timing tests are boundary-sensitive: sleep exactly at the limit → not killed;
  beyond → TLE with score 0 (phase 11 acceptance).
- Judging must use the language/io_mode recorded **on the submission**, not the
  statement's current one — open finding M7
  (`docs/reviews/2026-12-full-code-review.md`) if you touch `load_submission`.
- Statement edits supersede subtasks (`is_current`) — old results must survive
  edits (phase 17); all subtask reads filter `is_current`.