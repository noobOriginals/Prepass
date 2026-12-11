# Prepass — Project Plan

> Web app that hosts short programming tasks. Users receive an example input set,
> upload a single-file program, Prepass compiles and runs it against the hidden
> subtasks, and returns an aggregate score based on output correctness, time
> performance, and memory usage.

## 1. Confirmed decisions

| # | Decision |
|---|----------|
| 1 | Languages: Python, C++, Java (extensible later — extended in v2: Rust, C, Go; §9.1) |
| 2 | I/O: stdin/stdout **and** file-based |
| 3 | Auth: email/password; users and all data in a database (Postgres) |
| 4 | Scoring: weighted partial credit — output quality × time performance (memory is a hard constraint) |
| 5 | Users see the **example** subtask (input + expected output); all other subtasks are hidden |
| 6 | Hosting: self-hosted for now, designed to be cloud-deployable |
| 7 | Two statement types: **Curated** (curator-verified) and **User-uploaded** (user-written statements + evaluators; shown in the user-created category; can be submitted for curation; curators/moderators have **no liability** over user-created content/evaluation) |
| 8 | Statements are decomposed into multiple **subtasks** (not one giant test set), each with time, memory, and output requirements. 100% achievable only when all three are met. Aggregate score = total percentage across subtasks |
| 9 | Memory: harness-wide MAX enforced by the system; each statement author sets a per-subtask value **under** that max. Exceed → execution terminated → subtask score = 0 |
| 10 | Time curve: within target → 1.0; between target and limit → linear decay 1.0 → 0.25; beyond limit → killed → 0.0 |
| 11 | Submission rate limit: **15 / user / hour**, variable, admin-configurable |
| 12 | Example subtask shows the **expected output** to the user |
| 13 | User-uploaded statements **must** include reference solution(s) (used for curation auto-check) |
| 14 | Example subtask is **excluded** from the aggregate percentage (it is a preview, not a measured requirement); it has no weight in the total |
| 15 | Reference solutions are user-visible **only via an explicit prompt** (e.g. "Show reference solution" with a spoiler warning); hidden by default |
| 16 | Results page shows **time and peak memory** per graded subtask, plus the verdict and per-subtask score |
| 17 | Rate limit is **global only** (no per-statement override): 15 submissions / user / hour, admin-configurable |
| 18 | Aggregate formula uses hidden/graded subtasks only (excludes the example subtask) |

## 2. Product shapes

- **Statement** (problem): statement text (markdown), language, io mode (stdin | files;
  'both' is rejected at authoring since Phase 17 — legacy rows may exist),
  category (curated | user_uploaded), curation state, difficulty, author_id, creation/update times,
  submission rate profile (optional per-statement override of the global cap).
- **Subtask** (test unit): the atomic scored unit — one input set + expected output +
  requirements (time target/limit, memory limit, output comparison). Multiple subtasks per statement.
  Exactly one subtask (`example`) is visible to users (input + expected output shown);
  the rest are hidden (input and expected output never shown to users).
- **Submission**: user's uploaded code file for one statement.
- **Verdict/Score**: per-subtask results + aggregate percentage.
- **Roles**: user / author (statement contributor) / curator / moderator / admin.

Statement types:
- **Curated** — curator-verified before publishing. When a user-uploaded statement is
  approved in curation, it **moves to the Curated category** (its author remains the
  original uploader — tracked on the statement record).
- **User-uploaded** — any user creates their own statement, including their own
  statement text, subtasks, and **evaluator** (built-in comparison or a custom
  evaluator program). Shown in the user-created category with a "not curator-verified"
  label and the no-liability disclaimer. Can be submitted for curation.

Typical flow:
`browse (Curated / User-created tabs) → view statement + example subtask → upload code
→ judge pipeline (per subtask) → results page (per-subtask: verdict, time, memory, score;
total percentage; badge for curated vs user-created)`

## 3. Domain model (sketch)

- `User` — id, email (unique), password_hash (Argon2id), handle,
  role (user / author / curator / moderator / admin), created_at
- `Statement` — id, slug, title, statement_md, language (python/cpp/java),
  io_mode, category (curated / user_uploaded),
  curation_status (none | pending | approved | rejected),
  status (draft / published / closed), author_id,
  reference_solutions (jsonb: list of {language, source}),
  created_at, updated_at
- `Subtask` — id, statement_id, position, weight (default: equal),
  is_example (exactly one, hidden=false), hidden (true for non-example),
  io_mode (override), input (text and/or file bundle), expected_output (text and/or file bundle) | evaluator_spec,
  time_target_ms, time_limit_ms, memory_limit_mb (<= harness MAX),
  comparison (exact / numeric_tolerance / unordered_lines / file_diff / custom_evaluator),
  tolerance (numeric),
  // for custom_evaluator:
  evaluator_source (single file, e.g. Python script), evaluator_args (jsonb)
- `ExampleSubtask` — the one visible subtask per statement (subset of `Subtask`,
  `is_example = true`, `hidden = false`).
- `Submission` — id, statement_id, user_id, source_file, language, status
  (queued / compiling / running / scored / failed), created_at
- `JudgeRun` — submission_id, compile result, per-subtask results, aggregate
  percentage, duration, created_at
- `SubtaskResult` — subtask_id, verdict (correct / wrong_answer / time_limit_exceeded /
  memory_limit_exceeded / runtime_error / crash / compile_error),
  time_ms, memory_kb, output_score (0..1), time_factor (0..1), memory_ok bool,
  score (0..100 for this subtask), diff summary (non-sensitive, user-safe)
- `CurationRequest` — id, statement_id, submitter_id, reviewer_id (null until reviewed),
  decision (pending / approved / rejected), note (null until decided),
  decided_at, reference_solution_passed bool (auto-check result)
- `Score` — derived/cached from JudgeRun (aggregate + per-subtask), powering rankings
- `RateLimitConfig` — key (submission_per_user_hour), value (default 15), updated_by

## 4. Architecture

```
┌────────────┐   ┌─────────────┐   ┌──────────────┐
│  Frontend  │──▶│  API Server │──▶│  Postgres    │
│ (SvelteKit)│   │  (Rust/axum)│   │ (users,      │
└────────────┘   └──────┬──────┘   │  statements, │
                        │          │  subtasks,   │
                        ▼          │  submissions)│
                 ┌─────────────┐   └──────────────┘
                 │  Job queue  │      ┌────────────────┐
                 │ (Redis/LPQ) │─────▶│  Judge workers │
                 └─────────────┘      │  (sandbox)     │
                        |             └─────────────——─┘
                        │                     │
                        ▼                     ▼
                 ┌────────────┐       ┌────────────────┐
                 │  Object    │       │  File storage  │
                 │  storage   │       │  (local disk / │
                 │  (sources, │       │  S3-like)      │
                 │  bundles)  │       └────────────────┘
                 └────────────┘
```

- **Frontend** — SvelteKit (TypeScript), talks to the JSON API.
- **API server** — Rust + `axum`, `sqlx` (Postgres), Argon2id + JWT, multipart uploads,
  serves the frontend.
- **Queue** — Redis + `apalis` (or Postgres-backed) so submissions process in the background.
- **Judge workers** — pull jobs, run each subtask in a fresh sandbox, write results.
  Concurrency-limited per worker. Evaluator (custom scorer) executes in the same sandbox
  with the same limits.
- **Sandbox** — see §5. Untrusted code never runs on the API host.
- **Storage** — Postgres for metadata; sources on **local disk now** (the diagram's
  object-storage box is the target). An S3-compatible driver is **planned** — the
  abstraction is in place (`packages/prepass-storage`: `trait Storage` +
  `LocalDriver`; `STORAGE_DRIVER` accepts only `local` until the S3 driver
  lands), and keys stay relative in the schema so a driver swap never
  migrates data (cloud-deployable target).
- **Auth / API** — email/password (Argon2id) + short-lived JWT; admin-tunable rate limits
  (`RateLimitConfig`, default 15/user/hour, checked at submission time).
- **Deployable** — Compose for dev, self-hosted VM for production; containerized services
  designed to move to cloud later (no host-bound paths, env-based config).

## 5. Sandbox & scoring engine

Escape-hatch hardening:
- Docker containers per run (MVP): pinned base images per language
  (`python:3-alpine`, `gcc:14` / temurin for cpp/java), `--network none`,
  CPU/memory/pids limits, read-only rootfs, tmpfs workdir, non-root user, seccomp.
- Later: gVisor (`runsc`) or Firecracker microVMs.
- File-based mode: workspace directory mounted as tmpfs; input files copied in;
  program runs; output files collected and compared.
- **Evaluator runs in the same sandbox** with the same limits and **with access to the
  expected outputs** (never exposed to the user). Evaluator input:
  `(statement_dir, submission_output_dir, expected_dir)` or, for built-in comparisons,
  direct file/stdout comparison.
- Per-subtask `memory_limit_mb` enforced by the sandbox (`--memory` / cgroup);
  harness-wide MAX via `HARNESS_MEMORY_MAX_MB` (default 2048, env-configurable);
  authors may not set a per-subtask value above that (validated at authoring time).
  Exceeding → kill → subtask score = 0.

### Subtask scoring (per subtask)

- **Memory**: if peak memory > `memory_limit_mb` → terminate → subtask score = 0
  (verdict `memory_limit_exceeded`).
- **Time**:
  - time ≤ `time_target_ms` → time_factor = 1.0
  - time ≤ `time_limit_ms` → linear decay 1.0 → 0.25
  - time > `time_limit_ms` → kill → verdict `time_limit_exceeded` → subtask score = 0
- **Output** (built-in):
  - exact (whitespace-normalized) / numeric tolerance / unordered lines / file_diff:
    all outputs pass → output_score = 1.0; any failure → 0.0 (statement-specific custom
    partial credit is possible, curator-controlled).
- **Output** (custom evaluator): evaluator program returns JSON `{score: 0..1, reason: string}`
  → output_score = 1.0 × score; score ≥ 1.0 → correct, 0 ≤ score < 1.0 →
  wrong_answer (partial credit — displayed per subtask in the results);
  evaluator INFRASTRUCTURE failures (crash / timeout / invalid JSON / missing
  score) → runtime_error. The full contract, starter templates and the pinned
  failure modes: **docs/EVALUATORS.md**.
- **Subtask score** = `weight × output_score × time_factor` (0..1), memory_ok
  is a hard gate (score=0 if memory exceeded).

Problem-setting tooling (test generators, stress testing, the bulk-paste /
template / random-case form helpers): **docs/TEST-TOOLING.md**.

### Aggregate

```
total_pct = 100 × sum(subtask_weights × subtask_scores) / sum(subtask_weights)
```
where subtask_scores are already 0..1 (post weighting). The **example subtask is excluded** from the
aggregate: it is a preview for users, not a measured requirement. Aggregate is over hidden
graded subtasks only.

## 6. Curation workflow

1. Author submits a user-uploaded statement: statement text, language, io mode, example
   subtask (visible, with expected output), ≥1 hidden subtasks, reference solution(s),
   and an evaluator (built-in or custom).
2. **Auto-check**: Prepass runs the reference solution(s) against all subtasks in the
   sandbox. Failure → request rejected with the failure detail; author may fix and resubmit.
3. A curator reviews statement text, statement quality, scorer correctness, example,
   and hidden subtasks, then approves or rejects with a note.
   - **Approved** → statement moves into the Curated category (author remains original uploader).
   - **Rejected** → back to author with feedback; may be updated and resubmitted.
4. User-created statements remain in the user-created category with a "not curator-verified"
   badge and the liability disclaimer in the UI. (After curation approval the badge
   changes to "curator-verified" — the statement is now curated.)
5. Reference solutions (when provided) are visible to users **only via an explicit prompt**
   with a spoiler warning — hidden by default.
6. Curators/moderators have **no liability** for user-created content and evaluation —
   shown as an explicit disclaimer in the UI and on the statement header.

## 7. MVP scope (v1)

- Auth (email/password), roles: user / author / curator / moderator / admin.
- Author: create statement (text, language, io mode, example subtask, hidden subtasks,
  built-in or custom evaluator + reference solutions), submit for curation.
- Curator: (with auto-check) review submissions, approve/reject, see liability disclaimer.
- User: browse published statements (Curated / User-created tabs), view example subtask
  (input + expected output), optionally view the reference solution via an explicit prompt
  (spoiler warning), upload code, see per-subtask results (verdict, time, memory, score)
  + aggregate percentage, submission history.
- Judging: Python, C++, Java; stdin/stdout and file-based; built-in comparisons
  (exact, numeric tolerance, unordered lines, file diff) + custom evaluator programs.
- Curation pipeline: auto-check scorer vs reference solutions on submission.
- Admin: manage curators, view jobs/submissions, edit rate limit.
- Rate limit: 15/user/hour (admin-configurable).

## 8. Later (v3+ candidates)

Partly superseded by §9 — the v2 roadmap now schedules leaderboards, contests,
gVisor sandboxing, tags/difficulty, profiles, collections and discussions.
Still deferred: teams, multi-file submissions, hidden-test anti-cheat,
plagiarism detection, public sharing, streaming compilation logs, observability
dashboards, microVM (Firecracker) sandboxing, cloud deployment configs,
dynamic per-statement difficulty curves.

## 9. v2 roadmap (approved 2026-12-08)

The next development wave is organised around five roadmap categories plus a
dedicated security track. Implementation order and acceptance criteria lived in
`AGENTS.md` §4 (phases 9–34 — archived in `docs/history/roadmap.md`); this
section is the product-design record of **what** and **why**.

### 9.1 Confirmed decisions

| Decision | Choice |
|---|---|
| Audience | Public-ready, private-first |
| Sandbox isolation | runc default; **gVisor (runsc) fully supported** — one env var away (`SANDBOX_RUNTIME`), CI-tested, recommended for public deployments |
| Judge languages | Python, C++, Java (existing) **+ Rust, C, Go** |
| Test generators | CP-style generator programs (seed → input, expected computed by reference solutions) **and** lightweight authoring helpers |
| Reputation | Lean curation-based points (curator-accepted statement +10, first publish +1), shown on profiles |
| Leaderboards | Public by default + per-user opt-out |
| `io_mode=both` | Deferred — authoring API rejects it until semantics are defined |
| Statement edits | Always allowed; editing a curator-verified statement removes its verified badge until re-approved; edits blocked while a curation request is pending |
| Email/SMTP | Deferred — admin password-reset tool is the recovery path |
| File-based I/O | Full authoring + display UI (completes decision 2) |
| UI | Design-system refresh, dark mode, polished landing page |
| Storage | Driver abstraction now (S3 later); docs corrected |
| Testing | Playwright E2E in CI (main + manual), extended per feature phase |

### 9.2 Roadmap categories → phases

1. **Reliable judging infrastructure** (phases 9–12): production-grade
   isolation incl. gVisor support, accurate timing, multiple workers, queue
   recovery, more languages (Rust, C, Go).
2. **Problem-setting toolkit** (phases 20, 23): test generators, stress
   testing, special judges (custom evaluators polished), multiple reference
   solutions, problem validation + quality lint.
3. **Better curation** (phases 19, 24): editorial review checklists, revision
   history with diffs, reviewer comments, quality checks surfaced to curators.
4. **Community features** (phases 25–27): user profiles, contribution history,
   lean reputation, favourites, problem collections, per-statement discussions
   with reporting/moderation.
5. **Competitive programming features** (phases 28–32): tags, difficulty
   ratings, leaderboards (best-score based, opt-out privacy), timed practice
   sessions, and finally contests (scheduled windows + live standings).

Security is a first-class track: dedicated phases 9–10 (sandbox hardening +
gVisor; sessions/throttles/audit/CSP), woven through later phases (sanitized
markdown, rate limits, moderation queues), and verified end-to-end in phase 34
(authz matrix, hidden-data leak scans, CI audits). `docs/SECURITY.md` (phase 9)
carries the threat model, isolation tiers (runc vs runsc) and disclosure policy.

### 9.3 Still deferred (v3+ candidates)

Email/SMTP (verification, reset links, notifications); S3-compatible storage
driver implementation; `io_mode=both` semantics; dynamic/community difficulty
ratings; contest freeze rules & announcements; private messaging; multi-file
submissions; plagiarism detection; OpenAPI-generated types; streaming compile
logs; metrics dashboards; statement-version rollback (revision history is
read-only diffing).
