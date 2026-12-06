-- 0004: submission failure reason.
--
-- When a submission cannot be judged (e.g. the judging queue is
-- unavailable, or the stored source cannot be read), the submission row is
-- marked 'failed' and this message records why — shown to the author on the
-- results page. NULL for submissions that were never marked failed.

ALTER TABLE submissions
  ADD COLUMN failure_reason TEXT;
