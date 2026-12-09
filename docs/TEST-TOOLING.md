# Test generators, stress testing & authoring tooling

Phase 23 brought CP-grade problem-setting tooling to the authoring flow:
sandboxed **test generators** (per-seed candidate subtasks), a **stress-test**
action (does my reference solution reliably solve the generated cases?), and
lightweight **form helpers** (bulk paste, starter templates, random cases).
The custom-evaluator contract + templates live in `docs/EVALUATORS.md`.

## The generator contract

`statements.generator_source` holds a **Python** program (author-only data,
like the reference solutions — never public). The program:

- reads the **seed from `argv[1]`** (an integer, 0-based — one sandbox run
  per seed),
- prints **one subtask's stdin input to stdout** — captured FAITHFULLY
  (the trailing newline `print()` appends is part of the input; the author
  reviews every candidate),
- optionally reads `argv[2]` — a **path to a staged JSON file** carrying
  `statements.generator_args` (present only when the statement has args; a
  staged FILE, so the args never need shell-quoting in the run wrapper).

Generators are **UNTRUSTED CODE**: they run in the sandbox exactly like
submissions (Phase 9 hardening — `--network none`, read-only rootfs,
non-root, seccomp, CPU/memory/pids limits, the staging disk watchdog), one
container per seed, NEVER on the API/worker host (AGENTS §1).

`generator_args` is an arbitrary JSON document (bounded at 16 KiB — it is
configuration, staged verbatim into every seed's sandbox); the generator
decides its shape.

### Caps (documented decisions)

| Bound | Value | Notes |
|---|---|---|
| Seeds per run (`count`) | 1..=50 (default 5) | the API's cap; the migration's DB CHECK mirrors it |
| Generator stdout | 256 KiB | the generated input becomes a subtask row, so it stays within the per-subtask file budget; an oversized seed fails with a reason |
| Time budget | `JUDGE_GENERATOR_TIME_LIMIT_MS` (default 10 s) | the generator run + the expected-output runs + the stress re-judge — generous by design (an expected output that times out is not an expected output) |
| Memory | the harness-wide cap (`HARNESS_MEMORY_MAX_MB`) | a resource hog is OOM-killed → the seed fails |
| Reference-solution stdout | 8 MiB | the judge's per-file bound (`MAX_OUTPUT_FILE_BYTES`) |
| Rate limit | `statement_generate_per_user_hour` (default 5) | both actions share the key — one cost class; admin-editable |

## The generate flow (generate → review → save)

`POST /api/author/statements/{slug}/generate-tests` (owner; requires
`generator_source` + ≥1 reference solution + a stdin I/O mode) enqueues a
`generate_statement_tests` job (the Phase 20 queue contract: `job_type`
discriminator + both ids, finalize-own-row) and records a
`statement_generations` row in `running` (row-before-enqueue, rollback on
enqueue failure; one running generation per statement — 409).

For **each seed** the worker:

1. runs the generator in the sandbox (per-seed staging, attempt-suffixed);
2. runs **every reference solution** on the generated input (the statement's
   language pipeline, through the judge's own `execute_subtask` staging);
3. requires the solutions' stdouts to be **byte-identical** — the expected
   output must be unambiguous (stricter than the judge's
   whitespace-normalizing exact comparison on purpose: this is authoring
   ground truth, not grading). A disagreement fails the seed with a reason.

A seed yields a **candidate**: `(input, expected_output)` + per-seed metadata
(generator exit status, per-solution ok/timings). `comparison_type`
interaction (documented): generation produces `(input, expected_output)`
PAIRS — candidates enter the form with comparison `exact` (the generated
expected output's natural comparison); the author may adjust the comparison,
limits or weights per row before saving.

**Candidates return into the authoring form as DRAFT rows** — the author
reviews/edits them and saves via the EXISTING `PUT` (no new subtask schema,
no auto-save). Candidates enter with generous 1000/5000 ms time budgets
(the pipeline proved the reference solutions run within the generator
budget; the form's tight 100/500 defaults would unfairly decay solvers
before the author tunes them). The generated expected outputs never reach
the public surface — they become subtask rows like any author content.

### Failure modes

- Generator crash / timeout / oversized output / empty output, a reference
  solution failing a seed, disagreements → **that seed fails with a reason**;
  the job COMPLETES with partial results (one bad seed never sinks the run).
- **All seeds fail → the job fails** (`status = 'failed'`) with the per-seed
  reasons in the result.
- All seeds failed AND at least one failure was **transient** (a docker/IO
  blip) → the job is requeued (Phase 11 classification; the row stays
  `running` — a re-run starts fresh). A transient failure alongside
  successful seeds completes the run with partial results.
- Job-level failures (row/statement gone, reference-solution COMPILE
  failures, DB blips) follow the Phase 11 classification; the startup
  recovery + the Phase 8 reaper cover stuck rows (the Phase 20 machinery,
  verbatim).

## The stress-test action

`POST /api/author/statements/{slug}/stress-test` (owner; body
`{count, solution_index}` — the 0-based reference-solution index to judge,
default 0). Semantics (documented): **"does my reference solution reliably
solve the generated cases"** — the generation pipeline runs, then the
SELECTED solution is judged against every generated case with a FRESH run
compared to the agreed expected output using the judge's exact-match
semantics (whitespace-normalized — the candidate's natural comparison).

The fresh re-judge is the point: it catches **nondeterminism** (the solution
producing a different output than its expected-computing run), crashes and
timeouts that a single run would miss. Per-case results: pass/fail + reason
+ timing; seeds whose generation failed are reported as failed cases
carrying the generation reason. The UI renders the per-case report (kit
Table + pass/fail badges + summary).

## Generation-state storage (decision)

A **dedicated `statement_generations` table** (migration 0010), NOT a
generic jobs/result table. The repo already carries one state table per
async judge action (`statement_validations`, `curation_requests`,
`submissions`), each with the same shape: a typed status enum,
row-before-enqueue + finalize-own-row, a one-running-per-statement partial
unique index, a latest-per-statement composite index, and reaper/recovery
coverage. The generator job reuses that machinery verbatim, so a dedicated
table keeps the Phase 11/20 queue contracts uniform.

ONE table serves BOTH actions: `kind` ('generate' | 'stress') discriminates;
the two share the pipeline, the caps, the rate-limit key and the
one-running lock. `result` (jsonb) carries the per-seed outcomes (typed DTOs
on the API side; the schema contract test pins the SQL↔Rust seam).

Status semantics: `running` → `completed` (the job ran with ≥1 usable case —
a stress run's pass rate is the report, any rate completes) / `failed` (the
job ran but EVERY seed failed) / `error` (the job could not complete —
exhausted attempts, lost job, worker restart; `detail.reason` carries why).

**Files-mode stance (documented):** the generator produces STDIN inputs —
files-mode statements are rejected at the API (400) and fail closed in the
worker. File-mode generation is out of scope (the contract is "printing
subtask input"); revisit if a files-mode generator shape proves trivial.

## The API surface

- `POST /api/author/statements/{slug}/generate-tests` — `{count}` → 201 +
  the running row; 400s: no generator source, no reference solutions,
  files-mode, count out of 1..=50; 409 while one runs; 429 rate-limited;
  503 + rollback when the queue is down.
- `POST /api/author/statements/{slug}/stress-test` — `{count,
  solution_index}` → the same rules (+ the index must exist).
- `GET /api/author/statements/{slug}/generations/latest` — the LATEST row
  of either kind (the polling endpoint; the POST responses carry the created
  row). 404 when none has run. Owner-only (existence-hiding).

All three are owner-gated; the rows carry author-gated data (the author
wrote the generator + the reference solutions). No public endpoint reads
`statement_generations`.

## The UI flow (edit page)

- The **form** carries the generator fields (source textarea + args +
  starter templates) — saved with the statement via the existing
  POST/PUT. Generation runs the STORED generator (the panel explains the
  save-first rule).
- The **GeneratorPanel** (sibling of ValidationPanel) runs the two actions,
  polls the latest-generation endpoint (bounded 1.5 s polls, ~7.5 min bound
  — generation fans out over seeds), and renders: the per-seed results
  (generate) or the per-case report (stress), the failure reasons, and the
  **"Add N candidates to the form"** button.
- Candidates enter `StatementForm`'s subtask state as DRAFT rows
  (`pendingCandidates` prop → consumed once → the author reviews/edits →
  saves via the existing PUT). The generation state survives navigation:
  the panel re-loads the latest row on mount and resumes polling while it
  runs.

## The lightweight form helpers

Kept light by design (the spec's word) — each is client-side or trivial
parsing; the server remains the authority on what the rows become.

### Bulk paste (`#lib/bulk-paste.ts` — vitest-tested)

Paste multiple cases into a textarea; they parse into subtask rows.
**Format (documented):**

- Cases are **blocks separated by blank lines**.
- Within a block, a line of exactly `---` separates the INPUT from the
  EXPECTED OUTPUT: lines before it = input, lines after = expected.
- A block WITHOUT `---` is input-only (expected stays empty — pair it with
  the generator/reference solutions or fill it in).
- Extra `---` lines after the first belong to the expected output; CRLF is
  handled; empty blocks are skipped.

**Limitation (documented):** a case whose input or expected output contains
a BLANK LINE cannot be pasted this way — blank lines end blocks. Use the
generator, the random builder, or the per-case editors for those.

### Starter templates (`#lib/generator-templates.ts`)

A small set of starter generator programs (insert into the source field,
then adapt): **A + B sum** (two random integers on one line), **Count
vowels** (a random lowercase word), **Max of N** (8 random integers on one
line). Each follows the generator contract; the expected output is NOT part
of the template — it is computed through the statement's reference solutions
(the author writes the solution that solves the template's task).

### Random-case builder (`#lib/random-cases.ts` — vitest-tested)

Purely CLIENT-SIDE (no sandbox): generate N random small inputs within
author-specified bounds (integer range, values per case, how many — capped
at 50×50) and add them as input-only candidate rows. `Math.random` is fine
for a draft aid — the generator is the reproducible path.

## Key files

- `migrations/0010_test_generators.sql` — the generator columns + the
  `statement_generations` table (design notes inline).
- `apps/api/src/handlers/generation.rs` — the three endpoints + the shared
  start flow; `apps/api/src/queue.rs` — the enqueue; `apps/api/src/models.rs`
  — the typed DTOs.
- `apps/worker/src/generation.rs` — the pipeline (per-seed runs, agreement
  rule, stress re-judge, result shapes); `apps/worker/src/{models,queue,db}.rs`
  — the job type, dispatch/recovery/reaper, row functions.
- `apps/web/src/lib/components/{GeneratorPanel,StatementForm}.svelte`,
  `apps/web/src/lib/{bulk-paste,random-cases,generator-templates}.ts`.
- Tests: `apps/api/tests/generation.rs` (12), `apps/api/tests/schema.rs`
  (0010 contract ×2), `apps/worker/tests/statement_generation.rs` (9 — real
  judging incl. the stress report), vitest `bulk-paste.test.ts` +
  `random-cases.test.ts`.