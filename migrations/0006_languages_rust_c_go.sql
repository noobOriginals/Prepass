-- 0006: Phase 12 — extend the judge language enum with Rust, C and Go.
--
-- Additive only: existing rows/labels are untouched; the new labels append
-- to the end of the enum (enumsortorder), so existing ordinal values never
-- shift.
--
-- PostgreSQL transaction caveats for ALTER TYPE ... ADD VALUE (PG ≥ 12
-- semantics, we run PG 16):
--   * ADD VALUE takes exactly ONE value per statement — hence three
--     statements below, not one comma-separated list.
--   * It MAY run inside a transaction block (sqlx runs each migration file
--     in one transaction), BUT the new labels are not visible to the rest
--     of that transaction until it commits. Nothing in this migration
--     references the new values, so the constraint is irrelevant here; a
--     LATER migration in the same batch that both adds and uses a value in
--     one file would need splitting.
ALTER TYPE language ADD VALUE 'rust';
ALTER TYPE language ADD VALUE 'c';
ALTER TYPE language ADD VALUE 'go';