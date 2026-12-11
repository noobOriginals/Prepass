---
name: prepass-security
description: Use when touching API endpoints/DTOs/auth/sessions, the sandbox, or deploy configs, or when performing a code/security review — invariants, test patterns (authz matrix, leak scans), CSP rules, the review ritual.
---

# Prepass — security rules & review ritual

The hard invariants live in AGENTS.md §1/§6 (always on). This skill: the test
patterns that enforce them, CSP specifics, and the review ritual that produces
ID'd findings.

## Hard invariants (verify before claiming done)

1. Untrusted code runs only inside judge-worker sandboxes — never on the API host.
2. Hidden subtasks + expected outputs are never sent to the frontend. Every new
   DTO is a leak candidate — run the leak-scan pattern below.
3. The reference-solution endpoint is public **by design** (D-001;
   `docs/SECURITY.md` residual risk 9) — the UI spoiler gate is UX, not access
   control. Changing that is a product decision (DECISIONS.md), never an
   accident.
4. The JWT access token in localStorage is an accepted trade-off (D-002;
   SECURITY.md risk 10): header-only transport — never in URLs, no cookies.
5. Configuration via environment variables; no secrets in the repo; `.env` is
   gitignored.
6. The rate limiter is checked at submission time — never bypass it.

## Test patterns (reuse, don't reinvent)

- **Authz matrix** — `apps/api/tests/phase34_authz.rs`: every endpoint × role.
  Convention: per-role mutating targets are distinct resources, so a row whose
  two succeeding role columns share a resource can't produce leftover-state
  artifacts (duplicate 409 / missing 404) in place of the authz outcome. New
  endpoint → add a row.
- **Hidden-data leak scans** — `apps/api/tests/phase34_leaks.rs`: nonce markers
  in seeded hidden data; response bodies scanned raw **and** base64 (the
  files-mode wire shape). New surface exposing subtask/statement internals →
  extend the scan.
- **Containment suite** (phase 9): fork bomb → pids cap · memory hog → OOM ·
  disk filler → watchdog · network probe → blocked · escape probes → denied ·
  infinite loop → TLE. Runs under runc and runsc (CI: `judging-runsc` job).

## CSP rules

- The SPA inline boot script is hashed at startup and served as
  `script-src 'sha256-…'` (fallback + warning if not possible).
- `'unsafe-inline'` handling is scoped to `script-src` — `style-src`
  legitimately keeps it (SvelteKit inline styles).
- CSP hashes entity-DECODED script text while browsers hash RAW text for
  `<script>` — open finding L7 (review report) if you touch this area.
- Verified in the production build by `make smoke`.

## Review ritual (`docs/reviews/`)

A review is a fresh-context pass (ideally a separate agent/session — D-007)
that:
1. Runs the gates on the reviewed tree and records the results.
2. Does a secret/leak scan.
3. Writes findings with stable IDs — **C**ritical / **H**igh / **M**edium /
   **L**ow — each with proof (code path, test, or executable PoC) and a
   suggested fix.
4. Gives a verdict (releasable / fix-before-deploy / …).
5. Hands findings to the `docs/PROGRESS.md` fix queue (or Capture for triage).

**The reviewer reports; the reviewer never edits code** — fixes go through the
implementer loop (AGENTS.md §3). Template + worked example:
`docs/reviews/2026-12-full-code-review.md`. Security documentation:
`docs/SECURITY.md` (threat model, isolation tiers, residual risks, disclosure
policy, operator checklist).

## Audits

`make audit` (cargo audit + pnpm audit) is a CI gate. Known tracked warning:
chrono-unmaintained (documented). New audit ignores require a DECISIONS.md
entry.