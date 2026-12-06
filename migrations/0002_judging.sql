-- 0002: judging domain — submissions, judge runs, per-subtask results, cached scores.

CREATE TYPE submission_status AS ENUM (
  'queued',
  'compiling',
  'running',
  'scored',
  'failed'
);

CREATE TYPE subtask_verdict AS ENUM (
  'correct',
  'wrong_answer',
  'time_limit_exceeded',
  'memory_limit_exceeded',
  'runtime_error',
  'crash',
  'compile_error'
);

-- ---------------------------------------------------------------- submissions
-- source_file: storage key for the uploaded source (local disk or S3-like
-- object storage); the source itself never lives in Postgres.
CREATE TABLE submissions (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  statement_id UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  user_id      UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  language     language NOT NULL,
  source_file  TEXT NOT NULL,
  status       submission_status NOT NULL DEFAULT 'queued',
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX submissions_user_id_created_at_idx ON submissions (user_id, created_at DESC);
CREATE INDEX submissions_statement_id_idx ON submissions (statement_id);

CREATE TRIGGER submissions_set_updated_at
  BEFORE UPDATE ON submissions
  FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------- judge_runs
CREATE TABLE judge_runs (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  submission_id UUID NOT NULL REFERENCES submissions (id) ON DELETE CASCADE,
  status       submission_status NOT NULL DEFAULT 'queued',
  aggregate_score DOUBLE PRECISION CHECK (aggregate_score >= 0 AND aggregate_score <= 100),
  duration_ms  BIGINT CHECK (duration_ms >= 0),
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX judge_runs_submission_id_idx ON judge_runs (submission_id);

CREATE TRIGGER judge_runs_set_updated_at
  BEFORE UPDATE ON judge_runs
  FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------- subtask_results
-- Per-subtask verdict + measured time/memory + score components.
-- diff_summary is non-sensitive (user-safe): never contains hidden inputs or
-- expected outputs.
CREATE TABLE subtask_results (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  judge_run_id UUID NOT NULL REFERENCES judge_runs (id) ON DELETE CASCADE,
  subtask_id   UUID NOT NULL REFERENCES subtasks (id) ON DELETE CASCADE,
  verdict      subtask_verdict NOT NULL,
  time_ms      INT CHECK (time_ms >= 0),
  memory_kb    BIGINT CHECK (memory_kb >= 0),
  output_score DOUBLE PRECISION NOT NULL CHECK (output_score >= 0 AND output_score <= 1),
  time_factor  DOUBLE PRECISION NOT NULL CHECK (time_factor >= 0 AND time_factor <= 1),
  memory_ok    BOOLEAN NOT NULL,
  score        DOUBLE PRECISION NOT NULL CHECK (score >= 0 AND score <= 100),
  diff_summary TEXT,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  CONSTRAINT subtask_results_unique UNIQUE (judge_run_id, subtask_id)
);

CREATE INDEX subtask_results_judge_run_id_idx ON subtask_results (judge_run_id);
CREATE INDEX subtask_results_subtask_id_idx ON subtask_results (subtask_id);

-- ---------------------------------------------------------------- scores (cached)
-- Derived/cached from judge runs to power rankings without recomputation:
-- latest aggregate percentage per (user, statement).
CREATE TABLE scores (
  user_id      UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  statement_id UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  aggregate_pct DOUBLE PRECISION NOT NULL CHECK (aggregate_pct >= 0 AND aggregate_pct <= 100),
  computed_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, statement_id)
);
