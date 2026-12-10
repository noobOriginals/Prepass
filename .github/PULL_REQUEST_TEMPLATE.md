<!--
Thanks for contributing to Prepass!

Ground rules (AGENTS.md): work happens in phases on `main`, one phase per
commit; `make <target>` is the single entry point for everything (never mix
raw commands into the gates); docs/PROGRESS.md is updated in the same commit
as a phase completion. If your change is part of a phase, reference it.
-->

## Summary

<!-- What this PR does and why. One paragraph. -->

## Related issue / phase

<!-- e.g. "Closes #12" or "Phase 33 (first-run & release hygiene)". -->

## What changed

<!-- Bullet list of the user-visible / API / schema changes. Call out:
- new env vars (and whether deploy/.env.example + .env.example + DEPLOY.md
  were updated),
- migrations (additive only — no destructive schema changes),
- anything an operator must do on upgrade. -->

## Checklist

- [ ] `make lint` passes (fmt + clippy, no warnings)
- [ ] `make test` passes (full suite; brings Postgres + Redis up)
- [ ] `make web-check` + `make web-test` pass (frontend)
- [ ] User-visible changes: `make e2e` / `make smoke` still green (or the
      change is backend-only and they are unaffected)
- [ ] No hidden subtask / expected-output / reference-solution data exposed
      to the frontend (the leak-scan pattern; see docs/PLAN.md §1)
- [ ] Docs updated where the behavior changed (README / docs/DEPLOY.md /
      docs/PLAN.md / docs/SECURITY.md as applicable)
- [ ] CHANGELOG.md updated for user-visible changes
- [ ] No secrets, `.env` files, or host-bound paths committed