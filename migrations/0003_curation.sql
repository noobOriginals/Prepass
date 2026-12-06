-- 0003: curation workflow & rate limit configuration.

CREATE TYPE curation_decision AS ENUM ('pending', 'approved', 'rejected');

-- ---------------------------------------------------------------- curation_requests
CREATE TABLE curation_requests (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  statement_id UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  submitter_id UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  reviewer_id  UUID REFERENCES users (id) ON DELETE SET NULL,
  decision     curation_decision NOT NULL DEFAULT 'pending',
  note         TEXT,
  decided_at   TIMESTAMPTZ,
  -- Auto-check result: did the reference solution(s) pass all subtasks?
  -- NULL until the auto-check has run.
  reference_solution_passed BOOLEAN,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX curation_requests_statement_id_idx ON curation_requests (statement_id);
CREATE INDEX curation_requests_decision_idx ON curation_requests (decision);

CREATE TRIGGER curation_requests_set_updated_at
  BEFORE UPDATE ON curation_requests
  FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------- rate_limit_configs
-- Key/value configuration, admin-editable with an audit trail (updated_by).
-- Default: 15 submissions / user / hour (docs/PLAN.md §1 decision 11, §7).
CREATE TABLE rate_limit_configs (
  key        TEXT PRIMARY KEY,
  value      INT NOT NULL CHECK (value > 0),
  updated_by UUID REFERENCES users (id) ON DELETE SET NULL,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TRIGGER rate_limit_configs_set_updated_at
  BEFORE UPDATE ON rate_limit_configs
  FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- Seed the default global submission rate limit.
INSERT INTO rate_limit_configs (key, value)
VALUES ('submission_per_user_hour', 15)
ON CONFLICT (key) DO NOTHING;
