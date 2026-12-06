-- 0001: core domain — enums, users, statements, subtasks.
--
-- Design notes (see docs/PLAN.md §3):
--   * IDs are UUIDs (gen_random_uuid(), built into Postgres 13+).
--   * "Exactly one example subtask per statement" and "memory_limit_mb <= harness
--     max" are enforced in application code (Phases 3/4); the DB enforces the
--     structural constraints below.

-- ---------------------------------------------------------------- enums
CREATE TYPE user_role AS ENUM ('user', 'author', 'curator', 'moderator', 'admin');

CREATE TYPE statement_category AS ENUM ('curated', 'user_uploaded');

CREATE TYPE curation_status AS ENUM ('none', 'pending', 'approved', 'rejected');

CREATE TYPE statement_status AS ENUM ('draft', 'published', 'closed');

CREATE TYPE language AS ENUM ('python', 'cpp', 'java');

CREATE TYPE io_mode AS ENUM ('stdin', 'files', 'both');

CREATE TYPE comparison_type AS ENUM (
  'exact',
  'numeric_tolerance',
  'unordered_lines',
  'file_diff',
  'custom_evaluator'
);

-- ---------------------------------------------------------------- helpers
CREATE FUNCTION set_updated_at() RETURNS trigger AS $$
BEGIN
  NEW.updated_at := now();
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

-- ---------------------------------------------------------------- users
CREATE TABLE users (
  id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  email        TEXT   NOT NULL,
  password_hash TEXT  NOT NULL,
  handle       TEXT  NOT NULL,
  role         user_role NOT NULL DEFAULT 'user',
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  CONSTRAINT users_email_key  UNIQUE (email),
  CONSTRAINT users_handle_key UNIQUE (handle)
);

CREATE TRIGGER users_set_updated_at
  BEFORE UPDATE ON users
  FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------- statements
CREATE TABLE statements (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  slug         TEXT NOT NULL,
  title        TEXT NOT NULL,
  statement_md TEXT NOT NULL,
  language     language NOT NULL,
  io_mode      io_mode NOT NULL,
  category     statement_category NOT NULL DEFAULT 'user_uploaded',
  curation_status curation_status NOT NULL DEFAULT 'none',
  status       statement_status NOT NULL DEFAULT 'draft',
  author_id    UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
  -- List of {language, source}; reference solutions are user-visible only via
  -- an explicit prompt with a spoiler warning (docs/PLAN.md §6).
  reference_solutions JSONB NOT NULL DEFAULT '[]'::jsonb,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  CONSTRAINT statements_slug_key UNIQUE (slug)
);

CREATE INDEX statements_author_id_idx ON statements (author_id);
CREATE INDEX statements_category_status_idx ON statements (category, status);

CREATE TRIGGER statements_set_updated_at
  BEFORE UPDATE ON statements
  FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------- subtasks
-- One input set + expected output + requirements per subtask.
-- Exactly one subtask per statement is the example (is_example = true,
-- hidden = false); all others are hidden. The example is excluded from the
-- aggregate score (docs/PLAN.md §5).
CREATE TABLE subtasks (
  id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  statement_id    UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  position        INT  NOT NULL CHECK (position >= 0),
  weight          DOUBLE PRECISION NOT NULL DEFAULT 1.0 CHECK (weight > 0),
  is_example      BOOLEAN NOT NULL DEFAULT false,
  hidden          BOOLEAN NOT NULL DEFAULT true,
  -- Per-subtask I/O override; NULL inherits from the statement.
  io_mode         io_mode,
  input_text      TEXT,
  input_files     JSONB,
  expected_output TEXT,
  expected_files  JSONB,
  time_target_ms  INT  NOT NULL CHECK (time_target_ms > 0),
  time_limit_ms   INT  NOT NULL CHECK (time_limit_ms > 0),
  memory_limit_mb INT  NOT NULL CHECK (memory_limit_mb > 0),
  comparison      comparison_type NOT NULL DEFAULT 'exact',
  tolerance       DOUBLE PRECISION,
  evaluator_source TEXT,
  evaluator_args  JSONB,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  CONSTRAINT subtasks_example_hidden_chk CHECK (hidden = NOT is_example),
  CONSTRAINT subtasks_time_window_chk CHECK (time_limit_ms >= time_target_ms),
  CONSTRAINT subtasks_tolerance_chk
    CHECK (comparison <> 'numeric_tolerance' OR tolerance IS NOT NULL),
  CONSTRAINT subtasks_input_chk CHECK (input_text IS NOT NULL OR input_files IS NOT NULL),
  CONSTRAINT subtasks_expected_output_chk
    CHECK (expected_output IS NOT NULL OR expected_files IS NOT NULL),
  CONSTRAINT subtasks_statement_id_position_uniq UNIQUE (statement_id, position)
);

CREATE INDEX subtasks_statement_id_idx ON subtasks (statement_id);

CREATE TRIGGER subtasks_set_updated_at
  BEFORE UPDATE ON subtasks
  FOR EACH ROW EXECUTE FUNCTION set_updated_at();
