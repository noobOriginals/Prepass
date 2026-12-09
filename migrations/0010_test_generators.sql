-- 0010: Phase 23 — test generators, stress testing & authoring tooling.
--
-- Additive only (no destructive changes to existing data):
--
--   * `statements.generator_source` (nullable TEXT) + `statements.generator_args`
--     (nullable JSONB) — the author's test-generator program and its optional
--     arguments. The generator is a PYTHON program run in the sandbox (never
--     on the API/worker host — AGENTS §1): it reads a seed from argv[1] and
--     prints one subtask's stdin input to stdout. `generator_args` is passed
--     to the generator as a JSON document at argv[2] (a staged file path —
--     the args never need shell-quoting in the run wrapper). JSONB (not
--     TEXT) for the args: the repo's typed-jsonb convention (evaluator_args,
--     reference_solutions) and the API validates the bound at authoring.
--     Both are AUTHOR-ONLY data (the author view carries them; no public
--     surface does) — the generator is problem-setting tooling, like the
--     reference solutions.
--
--   * `statement_generations` — one row per generator run, mirroring
--     `statement_validations` (Phase 20) exactly:
--
--     DESIGN DECISION — generation-state storage: a DEDICATED table (not a
--     generic jobs/result table). The repo already carries one state table
--     per async author/judge action (statement_validations, curation_requests,
--     submissions), each with the same shape: a typed status enum, row-before-
--     enqueue + finalize-own-row, a one-running-per-statement partial unique
--     index, a latest-per-statement composite index, and reaper/recovery
--     coverage. The generator job reuses that whole machinery verbatim
--     (job_type discriminator + both ids in the payload), so a dedicated
--     table keeps the Phase 11/20 queue contracts uniform instead of
--     inventing a second state model.
--
--     DESIGN DECISION — one table for BOTH generator actions: `kind`
--     discriminates 'generate' (candidate subtasks for the authoring form)
--     from 'stress' (the selected reference solution judged against the
--     generated cases — "does my reference solution reliably solve the
--     generated cases"). The two actions share the entire pipeline (the
--     stress run reuses the generation pipeline and adds one judging pass
--     per case), the same caps, the same rate-limit key and the same
--     one-running-per-statement lock — a second table would duplicate all
--     of it. `result` (jsonb) carries the per-seed outcomes (candidates for
--     'generate', the per-case report + summary for 'stress'); the API
--     decodes both shapes as typed DTOs.
--
--     `status` semantics (enum `statement_generation_status`):
--       running   — queued/processing (result/detail NULL);
--       completed — the job ran and produced at least one usable case
--                   ('generate': >= 1 candidate seed; 'stress': the pipeline
--                   ran — the per-case pass/fail report IS the outcome, any
--                   pass rate is a completed run);
--       failed    — the job ran but NO seed produced a usable case
--                   ('generate'/'stress': every seed failed — the per-seed
--                   reasons live in result.seeds; detail.reason summarizes);
--       error     — the job could NOT complete (exhausted attempts, lost
--                   job, worker restart; detail.reason carries why). The row
--                   always reaches a terminal state with a reason.
--
--     `seed_count` carries the API's cap as a DB CHECK (1..=50) — the same
--     defense-in-depth stance as subtasks_time_window_chk (Phase 1).
--
--     Hidden-data rule: result carries GENERATED inputs/expected outputs and
--     reference timings — author-gated data (the author wrote the generator
--     and the reference solutions; the candidates become subtask rows like
--     any author content once saved via the existing PUT). Every endpoint
--     reading this table is OWNER-only; no public surface reads it, and the
--     generated expected outputs never reach the public surface.
--
--   * One-running-per-statement: a PARTIAL UNIQUE INDEX on
--     (statement_id) WHERE status = 'running' — the API's 409 pre-check is
--     the friendly path, the index is the race backstop (23505 → 409).
--     Both actions share the lock (one generator pipeline at a time per
--     statement).
--
--   * "Latest generation per statement" query pattern (the polling endpoint
--     GET /api/author/statements/{slug}/generations/latest): composite index
--     (statement_id, created_at DESC).
--
--   * `statement_generate_per_user_hour` rate-limit key — every generation
--     and stress run is sandbox work (per seed: one generator run + one run
--     per reference solution; the stress run adds the selected solution's
--     judging pass). Same cost class as validation/curation-submit; seeded
--     tighter than both because one request fans out over up to 50 seeds.
--     Admin-editable via the existing rate_limit_configs surface.

CREATE TYPE statement_generation_status AS ENUM ('running', 'completed', 'failed', 'error');
CREATE TYPE statement_generation_kind AS ENUM ('generate', 'stress');

ALTER TABLE statements
  ADD COLUMN generator_source TEXT,
  ADD COLUMN generator_args JSONB;

CREATE TABLE statement_generations (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  statement_id UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  -- 'generate' (candidate subtasks) | 'stress' (selected solution x cases).
  kind         statement_generation_kind NOT NULL,
  status       statement_generation_status NOT NULL,
  -- Requested number of generator seeds (the API's cap, 1..=50, as a DB
  -- CHECK — defense in depth, the subtasks_time_window_chk stance).
  seed_count   INTEGER NOT NULL CHECK (seed_count BETWEEN 1 AND 50),
  -- 'stress' only: the 0-based index into the statement's reference_solutions
  -- list — the solution judged against every generated case. NULL for
  -- 'generate'.
  stress_solution_index INTEGER,
  -- Structured detail — today only the error/summary reason (typed DTO on
  -- the API side); NULL on a completed run.
  detail       JSONB,
  -- Per-seed outcomes (typed jsonb — the worker writes, the API decodes):
  --   generate: {"candidate_count": n, "seeds": [...]}
  --   stress:   {"candidate_count": n, "seeds": [...], "cases": [...],
  --              "summary": {"total": t, "passed": p, "failed": f}}
  result       JSONB,
  -- The author who triggered the run (RESTRICT mirrors statement_validations
  -- .requested_by — users are never deleted, and the statement cascade
  -- removes the rows anyway).
  requested_by UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  completed_at TIMESTAMPTZ
);

-- One running generation per statement (API 409 pre-check + this backstop).
-- Both actions share it — one generator pipeline at a time per statement.
CREATE UNIQUE INDEX statement_generations_one_running_per_statement_uniq
  ON statement_generations (statement_id)
  WHERE status = 'running';

-- "Latest generation per statement" (the polling endpoint).
CREATE INDEX statement_generations_statement_created_idx
  ON statement_generations (statement_id, created_at DESC);

-- Rate-limit key for the generator endpoints (see the design note above).
INSERT INTO rate_limit_configs (key, value)
VALUES ('statement_generate_per_user_hour', 5)
ON CONFLICT (key) DO NOTHING;