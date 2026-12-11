# Prepass — Full Code Review Report

**Date:** 2026-12-10 · **Commit reviewed:** `4da23af` (main, == origin/main, tags v0.1.0/v0.2.0)
**Repo:** https://github.com/noobOriginals/Prepass (public — verified via GitHub API)
**Scope:** full codebase (~73k lines Rust/TS/Svelte): API server, judge worker + sandbox, frontend, migrations, deploy configs, scripts, CI. Deep-read by four parallel reviewers (API / worker / web / infra); every critical/high finding independently re-verified by the lead against the actual code paths (several with executable proofs).

> **Moved 2026-12-11** from the repo root during the docs restructure. The
> detail-section finding IDs (C1, H1, M1–M9, L1–L27 — 38 IDs) are the stable
> handles used by the `docs/PROGRESS.md` fix queue and are canonical where the
> exec summary's counts differ. Status at the move: M3 fixed doc-side
> (`cbb1933`); L19 + L20 recorded as accepted decisions (DECISIONS.md
> D-001/D-002, SECURITY.md residual risks 9–10); all other findings open.
> **Count corrected 2026-12-11**: the original "31 IDs" missed L21–L27 (the
> web/infra reviewers' findings, added after the count was taken); all seven
> are open and now enter the fix queue under batch R4.

---

## 1. Executive summary

This is an unusually well-engineered codebase: thorough test coverage (575 workspace tests + 140 Docker judging/containment tests + 177 frontend tests + 23 e2e), a genuine authz matrix (107 endpoints × 6 roles), hidden-data leak scans, honest security documentation, and careful queue/sandbox design. The internal Phase 34 security sign-off is largely deserved.

**However, the review found one CRITICAL gap the Phase 34 sign-off missed**, plus a permanent-corruption race, a scoring-fraud vector, and a cluster of deployment-hygiene issues:

| # | Severity | Finding |
|---|----------|---------|
| 1 | **CRITICAL** | Worker follows planted symlinks on staging **writes** → arbitrary-path, arbitrary-content write as root (worker container / host) — full compromise chain via the docker socket |
| 2 | HIGH | Worker container = host-root-equivalent (docker socket, no compensating hardening) — amplifier for #1 |
| 3 | MEDIUM | Concurrent curation submissions race → statement **permanently locked out** of curation (no DB backstop) |
| 4 | MEDIUM | `.etime`/`.peakmem` capture files can be forged by the submitted program → timing-score fraud / TLE bypass |
| 5 | MEDIUM | Documented `openssl rand -base64 32` for `POSTGRES_PASSWORD` breaks `DATABASE_URL` ~50% of the time (verified: sqlx parse failure on `/`) |
| 6 | MEDIUM | `make e2e` seeds a **publicly-known admin credential** into the production stack; it persists across `deploy-down` |
| 7 | MEDIUM | `backup.sh` writes DB dumps world-readable (644) |
| 8 | MEDIUM | `backups/` not in `.dockerignore` — real DB dumps ship to the build daemon on every build |
| 9 | MEDIUM | Worker judges with the statement's *current* language/io_mode, not the submission's recorded one |
| 10 | MEDIUM | CI has no `permissions:` block; actions tag-pinned, not SHA-pinned |
| 11 | MEDIUM | Production compose services lack resource limits and container hardening |
| 12–27 | LOW | 16 further findings (timing oracle, pagination overflow, error-string leaks, Java class-extraction bug, container-name collisions, …) |

**Bottom line:** fix #1 (and ideally #2) before any public deployment. The rest are batchable follow-ups. Details, proofs, and fixes below.

---

## 2. Secret / leak scan (the explicit ask)

**Result: the public repo is clean.** Method: every git blob in every ref (all 970 blobs across `main`, tags, and all 9 dependabot branches — `git rev-list --all --objects` + per-blob grep), plus the working tree.

Checked and **not found** anywhere in tracked files or history:

- `.env` files (never committed; `.gitignore` covers `.env`, `.env.*`, and `git check-ignore -v` confirms `deploy/.env` is ignored)
- Private keys (`-----BEGIN … PRIVATE KEY`), AWS keys (`AKIA…`), GitHub tokens (`ghp_…`), OpenAI-style keys (`sk-…`), Slack tokens, GitLab tokens
- Hardcoded passwords/secrets (only `.env.example` placeholders: `dev-only-change-me-please`, `change-me-use-openssl-rand` — clearly documented as insecure dev defaults)
- Local paths (`/Users/…`, `/home/…`, `C:\Users\…`) — zero hits in any blob
- No deleted-file history hiding secrets (`git log --all --diff-filter=D` is empty)

Local-only artifacts (all properly gitignored, verified with `git check-ignore -v`):

- `.env` (dev) — uses the **insecure dev-default JWT secret** and is stale (`JWT_ACCESS_TTL_SECS=900`, missing Phase 11+ keys). Dev-only, not committed; recreate from `.env.example` if it bothers you. Production fail-fast guards exist in code (`config.rs:153-181`: `ENVIRONMENT=production` rejects <32-char or known-dev JWT secrets — verified).
- `deploy/.env` (prod) — real-looking 32-hex secrets, mode `600`, untracked, absent from history. Good.
- `backups/` — two real dump+tar+manifest sets (42 users, argon2 hashes, test emails only — no real PII). **But mode 644 (world-readable)** — see finding #7.
- `var/`, `.cargo-home/`, `node_modules/`, e2e browsers — ignored. Good.

Informational:

- Commit author email `tcocarla@proton.me` is exposed in the public history (your own address; normal for a public repo, but be aware if you want it private — GitHub's "keep my email private" / noreply address would hide it).
- Repo description says "Fully vibe coded with locally hosted AI" — no sensitive info, but note the quality bar this sets for reviewers (it doesn't lower one: the code is good, see §6).

---

## 3. Functional verification (gates run on this tree)

All gates pass on the reviewed commit:

| Gate | Result |
|------|--------|
| `make test` (Postgres+Redis via compose) | **575 passed, 0 failed** (58 suites) |
| `make test-judging` (Docker sandbox + containment) | **140 passed, 0 failed** |
| `make web-test` (vitest) | **177 passed** |
| `make web-check` (svelte-check + build) | pass |
| `make audit` | green — 0 vulns; only the tracked `chrono` unmaintained warning + 2 documented sqlx-optional-backend ignores (`RUSTSEC-2026-0459`, `RUSTSEC-2023-0071` — code not in any build artifact) |

The test infrastructure is real (not vacuous): the authz matrix has a router-parsing coverage pin, the leak scans use per-run nonce markers with a non-vacuous sanity assert, and the containment suite attacks the sandbox (fork bomb, memory hog, disk filler, network probe, escape probes, infinite loop).

---

## 4. Findings

### CRITICAL

#### C1. Sandbox program can make the WORKER write arbitrary files to arbitrary paths (symlink-following write paths)

**Where:** `apps/worker/src/runner.rs:672-694` (subtask input staging), `runner.rs:1117-1181` (evaluator staging), `runner.rs:1085-1095` (capture copy), `apps/worker/src/seccomp.rs:58` (profile re-write); `docker/worker.Dockerfile` (no `USER` — worker runs as root, acknowledged in its header); `deploy/docker-compose.yml:192` (docker socket).

**Verified mechanism (lead re-verified every step):**

1. All subtasks of one submission share ONE staging dir (`StagingGuard`, `runner.rs:557-560`), bind-mounted rw at `/work` for every run; subtask dirs are `create_dir_all` + `chmod 0777` and **never cleaned between subtasks** (only deleted at job end, `runner.rs:137-141`). Subtasks run sequentially in position order (`runner.rs:604`).
2. The run root is `0777` with **no sticky bit** (`runner.rs:109-115`), and the sandbox runs as uid 1000 with `mkdir/mkdirat`, `symlink/symlinkat`, `unlink`, `rename`, `link` all allowed by the seccomp profile (`docker/seccomp-sandbox.json` — verified present). So the program can `mv /work/sub /work/sub.old`, `mkdir /work/sub`, and plant symlinks inside the fresh tree for **any later subtask position** (it doesn't need to know which are hidden — plant for all).
3. When the worker stages a later subtask, `std::fs::write(sub_dir.join("input.txt"), …)` (`runner.rs:679`) — and the files-mode variant (`runner.rs:685-691`) — **follow the planted symlink**. `create_writable_dir` is a no-op on the pre-existing dir and its `set_permissions` chmods *through* the link.
4. **Content control:** files-mode `input_files`/`expected_files` content is arbitrary bytes — the API only checks base64-decodability, non-empty, and size (`apps/api/src/validation.rs:445-485`; no text/UTF-8 check). A full ELF payload fits in one 64 KiB file.
5. **Worker identity:** root in the production container (`docker/worker.Dockerfile` has no `USER`).

**Exploit chain (production topology):** the write lands in the *worker container's* mount namespace (staging volume, sources volume, container rootfs) — not directly the host. But the worker container holds `/var/run/docker.sock`, and the worker execs the `docker` CLI immediately after the staging write (the next subtask's own `docker run`). So: overwrite the docker CLI path through the planted symlink with an attacker ELF → the next `Command::new(docker_bin)` exec runs it **as root inside the worker container** → socket → privileged container mounting `/` → **host root**. In a host-run worker topology (`scripts/dev.sh`, bare-metal), step 3 is direct host compromise as the worker's user.

**Same class, other worker write sites:** evaluator staging (`eval/<pos>`: `evaluator.py`, expected outputs, copied captures), and `seccomp::ensure_profile` re-writing `.seccomp-sandbox.json` into the run root before *every* container spawn — plantable directly at the 0777 run root with no rename trick (fixed-content write primitive). The curation auto-check / validation / generation pipelines reuse `execute_subtask` (`check.rs:425`, `generation.rs:521,705`), so an **author alone** triggers this via a malicious reference solution or generator — no submission needed.

**Why Phase 34 missed it:** Phase 34 hardened every worker **read**-back path against planted symlinks (`read_capped`, `collect_files`, `.peakmem`/`.etime` readers — correctly, with pin tests) and documented the inventory as "literally complete" (`docs/SECURITY.md` §1.2). The **write** side was not in the inventory.

**Fix (defense in depth):**
1. Before every worker write into a run dir: verify the target and each parent component are not symlinks (`symlink_metadata` walk) and open with `O_NOFOLLOW` (or `openat2` + `RESOLVE_NO_SYMLINKS`); fail the run as `JudgeError::Staging` on violation — mirror the Phase 34 read guards and pin tests.
2. Reset each subtask/eval dir before staging (`remove_dir_all` then fresh `create_dir_all`).
3. Structurally: give each container run its OWN staging subdir mounted at `/work`, so one run can never touch a future run's staging area.
4. Drop the `chmod 0777` + no-sticky-bit pattern on the run root (it is what enables the rename trick).

---

### HIGH

#### H1. Worker container is host-root-equivalent with no compensating restrictions

**Where:** `deploy/docker-compose.yml:187-193` (socket mount), `docker/worker.Dockerfile` (runs as root, no `cap_drop`/`security_opt`/`read_only` on the worker service).

The socket mount grants the **full Docker API** while the worker needs only a narrow slice (container create/start/kill/inspect, image pull, `docker volume inspect` for the seccomp host-path resolution — `apps/worker/src/staging.rs:116`). This is honestly documented as irreducible (`docs/SECURITY.md` §7.1), but it is also the amplifier that turns C1 into host compromise, and the worker service itself is unhardened (root, no cap-drop, no no-new-privileges, no resource limits).

**Fix:** front the socket with a restricted proxy (`tecnativa/docker-socket-proxy` scoped to the needed endpoints), or run the judge on a dedicated docker host/VM (or rootless docker). At minimum: `cap_drop: [ALL]`, `security_opt: [no-new-privileges:true]`, and non-root user mapped to the socket gid if the socket stays.

---

### MEDIUM

#### M1. Concurrent curation submissions race → the statement is permanently locked out of curation

**Where:** `apps/api/src/handlers/curation.rs:292-303` (pending check), `:327-349` (INSERT + unguarded statement flip); no DB backstop (`migrations/0003_curation.sql` creates only plain indexes).

The "one pending request per statement" rule is a `SELECT … WHERE decision='pending'` **outside any transaction**, followed by an INSERT and an unguarded `UPDATE statements SET curation_status='pending'`. Two concurrent submissions (double-click, client retry — both fit inside the 5/hour budget) both see no pending request and both commit. Unlike every sibling rule (validations/generations/practice sessions all cite a partial unique index as the race backstop), this one has none.

**Consequence (traced):** once one request is decided, `curation_status` leaves `'pending'`; the other can then **never** be decided (approve/reject flips are guarded on `curation_status='pending'` → 0 rows → 409) and the author can **never** resubmit (the pending check finds the stuck request → 409). Permanent lockout + a zombie in the curator inbox, from a benign double-click.

**Fix:** `CREATE UNIQUE INDEX curation_requests_one_pending_per_statement ON curation_requests (statement_id) WHERE decision='pending';` + map SQLSTATE 23505 to the existing 409; guard the statement flip inside the tx (`AND curation_status <> 'pending'` + `rows_affected()` check).

#### M2. Submitted program can forge `.etime`/`.peakmem` → timing-score fraud

**Where:** `apps/worker/src/runner.rs:1255` (wrapper writes `./.etime` with a plain `echo … > ./.etime` redirect), `runner.rs:1305-1308` (`.peakmem` probe), `runner.rs:877-892` (TLE classification trusts `program_time_ms` with no plausibility check).

The subtask dir is 0777 and owned-writable by uid 1000; the wrapper also runs as uid 1000. The program pre-creates `./.etime` (value `0`, mode 444) just before exiting; the wrapper's redirect fails with EACCES, `set +e` lets the script continue, and the forged value survives. `read_program_time_ms` parses it unchecked → `time_factor = 1.0`, TLE never fires — a program can run to the hard-kill deadline (`limit + grace`) and score as instant: up to 0.75×weight per subtask of leaderboard fraud. Same for `.peakmem` (reported-memory forgery; the hard gate itself stays cgroup-enforced).

**Fix:** wrapper uses `set -o noclobber` (or `rm -f` immediately before the write) so a pre-existing file can never shadow the real measurement — a failed write then yields `None` → wall-time fallback, which never favors the program; or pass a per-run nonce capture name; or sanity-bound `.etime` against container wall time.

#### M3. Documented secret-generation command breaks `DATABASE_URL` ~50% of the time

**Where:** `deploy/.env.example:4-5` + `docs/DEPLOY.md:141` recommend `openssl rand -base64 32` for `POSTGRES_PASSWORD`; `deploy/docker-compose.yml:54,68,115,137,156` interpolate it raw into `postgres://prepass:${POSTGRES_PASSWORD}@postgres:5432/prepass` with no URL-encoding anywhere in the codebase.

base64 alphabets include `/`; P(no `/` in a 44-char secret) ≈ 50%. **Verified empirically** against the workspace's sqlx 0.8.6: `PgConnectOptions::from_str("postgres://prepass:pa/ss@127.0.0.1:5432/prepass")` → `PARSE ERROR: invalid port number`. Operators following the docs hit a dead stack roughly half the time (and the repo's own scripts already do it right: `scripts/verify-backup-roundtrip.sh:76`, `scripts/e2e.sh:86` use `openssl rand -hex`).

**Fix:** recommend `openssl rand -hex 32` for `POSTGRES_PASSWORD` (base64 remains fine for `JWT_SECRET` — not a URL); note why in the comment.

#### M4. `make e2e` seeds a publicly-known ADMIN into the production stack — and it persists

**Where:** `scripts/e2e.sh:41-42` (`E2E_ADMIN_EMAIL=e2e-admin@prepass.local` / `E2E_ADMIN_PASSWORD=e2e-admin-throwaway-password` — both in the repo), `:116` (`make deploy-seed`), teardown `:50-57` (`deploy-down` keeps named volumes).

The seed binary's production guard only refuses known-dev-defaults and <8 chars (`apps/api/src/bin/seed.rs:70-75`) — `e2e-admin-throwaway-password` passes. `docs/DEPLOY.md` §7.1 presents `make e2e` as the standard verification command without repeating the warning that it targets the same stack as production. Anyone who reads the repo knows an admin login for any deployment where `make e2e` was ever run, surviving every restart.

**Fix:** refuse the default password unless an explicit opt-in env is set; or add post-run cleanup of the e2e admin; or at minimum surface the warning in DEPLOY.md §7.1 and `make e2e`. (`scripts/smoke.sh` has the same pattern at lower severity — predictable `smoke-password-<epoch>` user accounts, no cleanup.)

#### M5. `backup.sh` writes backup artifacts world-readable

**Where:** `scripts/backup.sh:72-94` — no `umask`, no `chmod`. Confirmed on this machine: `backups/prepass-dump-*.sql.gz` are `-rw-r--r--`. The dump contains Argon2 hashes, emails, handles, and metadata; the sources tar contains user code. On any multi-user host, every local user can read the full DB. (The roundtrip script avoids this only because `mktemp -d` creates 700 dirs.)

**Fix:** run under `(umask 077 …)` or `chmod 700 "$DEST"` + `chmod 600` each artifact; document that DEST should be private.

#### M6. `.dockerignore` does not exclude `backups/` — real DB dumps enter the build context

**Where:** `.dockerignore:15-16,33-35` excludes `var`, `data`, `.env*`, `deploy/.env` — but **not** `backups/` (confirmed). The build context is the repo root (`deploy/docker-compose.yml` build sections), so every `--build` ships whatever is in `backups/` to the daemon (and any remote builder/cache). The Dockerfiles never `COPY` it, but it transits the context — exactly what the file's own comment says must never happen. Latent variant: the root-anchored `.env*` patterns would not exclude a SvelteKit-conventional `apps/web/.env`, and `docker/api.Dockerfile:17` does `COPY apps/web apps/web`.

**Fix:** add `backups`, `**/.env`, `**/.env.*` (and optionally `**/*.sql.gz`, `**/*.tar.gz`).

#### M7. Worker judges with the statement's CURRENT language/io_mode, not the submission's recorded one

**Where:** `apps/worker/src/runner.rs:579` (`prepare_and_compile(…, statement.language, …)`), `:605-613` (`statement.language` + `st.io_mode.unwrap_or(statement.io_mode)`); `SubmissionRecord.language` is loaded (`models.rs:752`, `db.rs:114`) but never used. Statement `language`/`io_mode` ARE editable via PUT (`handlers/statements.rs:1052,1068`).

If an author edits the statement's language while submissions sit in the queue (realistic with `WORKER_CONCURRENCY=1` + backlog), queued submissions are staged/compiled/run under the NEW language's pipeline (e.g. a `.py` source staged as `solution.cpp`, compiled with g++) — silent result corruption, no version pinning.

**Fix:** judge against `submission.language` (the language the source was actually written in), or reject/flag submissions whose recorded language ≠ current statement language.

#### M8. CI: no `permissions:` block; actions tag-pinned, not SHA-pinned

**Where:** `.github/workflows/ci.yml` (whole file — confirmed no `permissions:`).

Every job runs with the repository-default `GITHUB_TOKEN` scope; a compromised third-party action or malicious dependency script holds a broader token than needed. `actions/checkout@v4`, `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2`, `pnpm/action-setup@v4`, `actions/setup-node@v4` are mutable-tag pins — a moved/compromised tag executes with the job's token. (Dependabot's github-actions ecosystem keeps tags current but does not make them immutable.)

**Fix:** top-level `permissions: contents: read`; pin actions to commit SHAs.

#### M9. Production compose services have no resource limits and no container hardening

**Where:** `deploy/docker-compose.yml` — none of postgres/redis/api/worker/migrate/seed set `mem_limit`/`cpus`/`pids_limit`, `cap_drop`, `security_opt`, `read_only`, or log-rotation options. The *sandbox* containers are well-limited, but the long-running services are not: a buggy/compromised api or worker can exhaust host RAM/disk (unbounded container logs included) and take down the sandbox host that runs untrusted code.

**Fix:** at minimum `cap_drop: [ALL]` + `no-new-privileges` + memory/pids limits + `logging: max-size` per service.

---

### LOW

#### L1. Login response-time oracle reveals whether an email is registered (the code comment claims the opposite)
`apps/api/src/handlers/auth.rs:158-163` — comment says "Always run the hash verification so response time does not reveal whether the email exists", but the `None` branch skips argon2id entirely (sub-ms vs tens of ms). The per-email throttle doesn't help (attacker varies the email). **Fix:** verify against a fixed dummy hash when the user is `None`.

#### L2. TOCTOU: a statement edit can slip underneath a concurrent curation request
`handlers/statements.rs:1032-1036` (check on the pre-tx row) vs `:1052,:1068` (UPDATEs carry no `curation_status` guard). Interleaving defeats the Phase 17 pending-lock: the reviewer payload serves current content while the request pins an older revision. **Fix:** `AND curation_status <> 'pending'` on the edit UPDATEs + 409 on `rows_affected()==0`.

#### L3. Pagination offset overflows i64 → 500 (unauthenticated reachable)
`apps/api/src/pagination.rs:44-61` — `page >= 1` is the only bound; `?page=9223372036854775807&per_page=100` makes `offset()` overflow (verified by hand: wraps to **-200** → Postgres rejects negative OFFSET → 500; debug builds panic). Cheap 500-generator on `/api/statements`, tags, leaderboards. **Fix:** cap `page` or compute in i128.

#### L4. Raw Redis error strings returned to clients in 503 bodies
`apps/api/src/queue.rs:40-49,61-70,88-92,123-127` — `redis::Error` Display (can carry backend connection details) embedded in response bodies, inconsistent with the crate's own no-leak rule (`error.rs`). **Fix:** log server-side, return a fixed message.

#### L5. `evaluator_args` has no size bound
`apps/api/src/validation.rs:340-350` — `generator_args` capped 16 KiB, `evaluator_source` 64 KiB, but `evaluator_args` (arbitrary JSON per subtask) is unbounded (only axum's 2 MB body limit). **Fix:** add a 16 KiB serialized-size cap.

#### L6. Concurrent handle changes race to a 500 instead of 409
`handlers/auth.rs:250-275` — check-then-update inside one tx, but two concurrent changes to the same target handle both pass; the second hits the unique violation unmapped → 500. **Fix:** map 23505 to the existing 409 (register path already does).

#### L7. CSP hashes entity-DECODED script text; browsers hash RAW text for `<script>`
`apps/api/src/csp.rs:11-19,243+` — per the HTML spec, `<script>` is a raw-text element (no character-reference decoding), so the module's premise is inverted. Fails **closed** (a mismatched hash blocks the boot script, not bypasses CSP), and the real-build integration test pins it — so this is a correctness/documentation issue, not a vulnerability. **Fix:** hash raw bytes (simpler, spec-correct) or correct the doc comment.

#### L8. Container names collide across submissions (8-hex truncation)
`apps/worker/src/runner.rs:198-200` — `prepass-<8 hex>-<kind>-<pos>`; two different runs sharing 8 hex chars collide, and `docker rm -f` before spawn kills the earlier run's live container (transient failure → retry). Also statement-id-based seeds collide for concurrent checks of the same statement (`check.rs:160-167`). **Fix:** use the full UUID (or ≥16 hex chars).

#### L9. Disk watchdog is burst-raceable and countable-around
`apps/worker/src/docker.rs:241-271` — documented best-effort (§6 of SECURITY.md): one poll-interval of overshoot, and a program can cycle writes/deletes to stay under every poll. Acceptable as documented; a hard quota would need per-run tmpfs `--storage-opt size=` or xfs project quotas.

#### L10. `memory.peak` includes page cache → false `memory_limit_exceeded` on I/O-heavy runs
`apps/worker/src/runner.rs:845-846,1305-1308` — cgroup v2 `memory.peak` counts reclaimable page cache from the program's `/work` writes; an I/O-heavy program under the limit can be scored 0 without any OOM. Narrow edge (modern kernels + I/O-heavy). **Fix:** treat `peak > limit` without `oom_killed` as a warning, or bound program writes tighter.

#### L11. `run_sandbox` can leave a container running unmonitored on the `try_wait` error path
`apps/worker/src/docker.rs:245-249` — returns `Err` without killing the container. Rare (waitid failure), self-heals via retry's `rm -f`. **Fix:** kill+rm on every early return after spawn.

#### L12. `evaluator_args` is accepted, stored, exposed — but never passed to the evaluator
`apps/worker/src/runner.rs:1183-1188` — the evaluator wrapper is hardwired (`python3 ./evaluator.py <submission> <expected>`); the API validates the field and PLAN.md §3 lists it, but it's a silent no-op. An author setting it (e.g. tolerance config) gets an evaluator that ignores them, with no error. **Fix:** pass them (staged JSON, not shell text) or reject non-null until implemented.

#### L13. Worker/API build images use floating tags
`docker/worker.Dockerfile:17,33`, `docker/api.Dockerfile:17,24,33` — builder/runtime images by tag (documented as build-stage-only for the API, but the worker runtime ships). Sandbox images — the untrusted-code surface — are correctly digest-pinned and enforced at runtime. Docker CLI download (`worker.Dockerfile:39`) is version-pinned but checksum-unverified (the CI's gVisor download *is* sha512-verified — the standard exists in-repo), and x86_64-only without that being stated in DEPLOY.md §2. **Fix:** digest-pin builder/runtime images; verify the CLI tarball sha256; state the arch requirement.

#### L14. Generation subtasks hardcode limits instead of config
`apps/worker/src/generation.rs:793-794` — `synthetic_subtask` hardcodes `memory_limit_mb: 2048` / `time_limit_ms: 10_000` while the comment claims "harness memory cap"; with `HARNESS_MEMORY_MAX_MB ≠ 2048` the generation container disagrees with both config and scoring window. **Fix:** use config values.

#### L15. Java main-class extraction matches `public class X` inside comments/strings
`apps/worker/src/languages.rs:281-308` — `find_public_class` scans for the first `"public class "` prefix anywhere in the source. **Verified by executable replication:** a valid Java submission whose *comment* mentions `public class OldName` before the real class is staged as `OldName.java` → javac fails ("class Main is public, should be declared in a file named Main.java") → spurious `compile_error`. (Extraction is restricted to `[A-Za-z0-9_]`, so it is not an injection vector.) **Fix:** only accept matches at a declaration position (line-start after optional modifiers, outside comments/strings), or compile with `javac` and read the real class from the error/`-Xlint` output.

#### L16. Worker healthcheck hardcodes the heartbeat path
`docker/healthcheck-worker.sh:5` — ignores `WORKER_HEARTBEAT_FILE` (works today because compose sets both to the same value; an operator override silently breaks the healthcheck). **Fix:** `${WORKER_HEARTBEAT_FILE:-/tmp/prepass-worker-heartbeat}`.

#### L17. API has no graceful shutdown
`apps/api/src/main.rs:48-50` — plain `axum::serve(...).await`; every deploy SIGTERMs mid-request (the worker *does* drain). **Fix:** `with_graceful_shutdown` on SIGTERM.

#### L18. Migration 0008 backfill lacks an idempotency guard
`migrations/0008_revisions.sql:65-100` — no `ON CONFLICT DO NOTHING`/`WHERE NOT EXISTS` (every other seeded migration has one). sqlx runs each migration once, so normal operation is safe; a manual replay aborts on the unique index. **Fix:** add `ON CONFLICT (statement_id, revision_no) DO NOTHING`.

#### L19. Reference-solution "spoiler" gating is UI-only; the endpoint is public
`apps/web/src/routes/statements/[slug]/+page.svelte:117-138` + `apps/api/src/handlers/submissions.rs:796-814` — the endpoint requires no auth and has no rate limit; the only gate is a `confirm()` dialog. This matches the documented product intent (a UX spoiler, not access control — Phase 5 decision, noted in PROGRESS.md), but if the spoiler is ever meant to be an access boundary, `confirm()` is not it. Anyone can script-harvest reference solutions for all published statements. **Fix:** document explicitly that the spoiler is UX-only; if gating is ever desired, require auth + rate-limit.

#### L20. JWT stored in localStorage (XSS-impact amplifier)
`apps/web/src/lib/api.ts:23-36` — any future XSS would immediately yield account takeover until expiry/`auth_version` rotation. No other leakage paths found (header-only, same-origin, never in URLs; no CSRF exposure since there are no cookies). Given the verified sanitizer + script-hash CSP, localStorage is a defensible trade-off — **record the decision** or move to httpOnly cookie + CSRF token.

#### L21. Inconsistent (mostly missing) `encodeURIComponent` on route params interpolated into API paths
~20 call sites across `routes/` and `lib/components/` (full list in the web review; e.g. `statements/[slug]/+page.svelte:63,106,130`, `DiscussionThread.svelte:107,151,…`, `admin/+page.svelte:227,…`) vs ~8 encoded correctly. SvelteKit URL-decodes route params, so a percent-encoded `/`/`?`/`#` inside a slug would alter the outgoing path. Not exploitable today (slugs/handles/UUIDs are server-constrained, same-origin) — a robustness/consistency sweep. **Fix:** wrap every path-interpolated param in `encodeURIComponent()`.

#### L22. Auxiliary-fetch failure silently downgrades a signed-in user to the anonymous view
`apps/web/src/routes/statements/[slug]/+page.svelte:72-95` — `me()`, submissions, and practice-session fetches share one `catch` that nulls `currentUser`; a transient 5xx on any of them hides the submit/favourite/collection UI for that page load. State bug, not a security hole. **Fix:** per-call `.catch` (as the contests call already does).

#### L23. `style` attributes survive markdown sanitization (in-app UI redressing)
`apps/web/src/lib/markdown.ts:39-58` — verified empirically: inline `style` survives (e.g. `position:fixed` overlays). Exfiltration is blocked by CSP; impact limited to in-page deception. **Fix (optional):** `FORBID_ATTR: ['style']` if statement markdown never needs inline styles.

#### L24. Production Redis has no authentication
`deploy/docker-compose.yml` — reachable only from the internal bridge (no published ports — good), so exposure is limited to api/worker containers; a compromised API could inject/flood queue jobs (DoS — job payloads are ids the worker resolves via the DB, not code). **Fix (optional):** `--requirepass`.

#### L25. `deploy/.env.example` missing variables the stack/docs reference
`JUDGE_GENERATOR_TIME_LIMIT_MS` (consumed by compose + DEPLOY.md:151), `PREPASS_API_IMAGE`/`PREPASS_WORKER_IMAGE` — cosmetic; compose defaults apply.

#### L26. Doc nits
`docs/DEPLOY.md:658` calls the dev compose "`docker/compose` at the repo root" (it's `./docker-compose.yml`); `:276` says `/health` is "used by the API's compose healthcheck" (compose actually uses `/health/ready`; `/health` is the Dockerfile `HEALTHCHECK`).

#### L27. `smoke.sh` leaves test users/statements on the production stack
`scripts/smoke.sh:18-20` — predictable `smoke-password-<epoch>` accounts, no cleanup. Low risk (role `user`, own data only) but accumulates junk on real deployments. **Fix:** note in DEPLOY.md §7 or add cleanup.

---

## 5. What's done well (verified, not just claimed)

- **Auth:** HS256 pinned via `Validation::new(Algorithm::HS256)` (no alg confusion); `exp`+`sub` required, leeway 0; `av` claim ↔ `users.auth_version` checked per request (password change/reset invalidates all sessions); roles re-read from DB per request; Argon2id at OWASP-minimum params (19 MiB, t=2, p=1); hash never serialized.
- **SQL injection:** every user input bound via `$n`; all `format!`-built SQL concatenates only compile-time constants; ILIKE patterns properly escaped + `ESCAPE '\'` pinned + unit-tested; sort keys whitelisted; `q` length-capped.
- **Authorization/IDOR:** the phase-34 authz matrix (642 cells) is real, with a router-parsing coverage pin; owner-only surfaces consistently 404 (existence-hiding); private collections/contests 404 for strangers; the approve/reject decision ordering was re-verified tx-safe by the reviewer.
- **Hidden-data leakage:** public DTOs built explicitly; every subtask read filters `is_current`; example preview filters `is_example AND is_current`; leak scans use nonce markers with a non-vacuous sanity assert; the reference-solution endpoint correctly excludes draft/closed.
- **Uploads:** size + extension validated; the uploaded **filename never reaches the filesystem** (server-generated UUID key); `resolve_key` rejects absolute/traversal keys component-wise with a `starts_with` backstop; atomic write-then-rename.
- **Sandbox:** every documented layer verified present in code — `--network none`, `--read-only`, tmpfs, mem=swap, cpus, pids, fsize+core ulimits, cap-drop ALL, no-new-privileges, user 1000, explicit runtime (fail-fast probe, never silent), single bind mount, digest-pinned images enforced at runtime, deny-by-default seccomp with the claimed removals actually absent, daemon-fallback documented and logged. No shell/command injection anywhere: every host spawn is `Command::new(docker_bin).args([...])` (array args), and the only user-influenced strings inside `sh -c` are numeric positions and the `[A-Za-z0-9_]`-restricted Java class name.
- **Queue:** BLMOVE-claim-from-tail vs LPUSH-head = FIFO; byte-exact LREM acks (UUID payloads → no cross-job deletes); startup recovery before the reaper (no double-handling); finalize-own-row for validation/generation (stale jobs can't clobber newer rows); graceful drain matching the compose `stop_grace_period`.
- **Frontend:** exactly one `{@html}` sink, fed only by the sanitized renderer; DOMPurify config empirically probed against ~40 adversarial vectors (mXSS, entity-encoded schemes, srcset, template breakouts — all stripped); no open redirect (`safeNext()` rejects `//`, `/\`, backslashes, control chars); token never in URLs; client-side checks are consistently mirrors of server-enforced rules.
- **Infra:** prod compose keeps Postgres/Redis unpublished on an internal network, API loopback-only, secrets via `${VAR:?}`, `ENVIRONMENT=production` engages the fail-fast guards; seccomp profile embedded via `include_str!`; scripts quoted + `set -euo pipefail` + `bash -n` clean; `restore.sh` requires explicit confirmation; gVisor CI tarball sha512-verified; hooks opt-in and CI is the real gate.
- **Docs honesty:** DEPLOY.md/SECURITY.md claims spot-checked against code and found accurate (image pins identical across all five locations; CSP smoke check really recomputes hashes; residual-risk list is candid).

---

## 6. Prioritized recommendations

1. **Before any public deployment:** fix **C1** (symlink-safe worker writes + per-run staging isolation + dir resets) and **H1** (socket proxy or dedicated docker host + worker container hardening). Add pin tests mirroring the Phase 34 read-side guards.
2. **Next:** **M1** (one-line unique partial index + 23505 mapping), **M2** (noclobber/nonce capture names), **M3** (hex secret recommendation — one doc line, saves half of all deploys), **M4** (e2e admin opt-in/warning), **M7** (judge by `submission.language`).
3. **Hygiene batch:** M5/M6 (backup perms + dockerignore), M8/M9 (CI permissions + compose hardening), then the LOW list (L1 login timing, L3 pagination cap, L4 error strings, L15 Java class extraction, L8 container names are the most worth doing).
4. **Record the decisions** behind L19 (public reference-solution endpoint) and L20 (localStorage JWT) so the next reviewer doesn't re-litigate them.

---

## Appendix A — Verification methods

- **Secret scan:** all 970 blobs across all refs grepped for key/password/path patterns; `git check-ignore -v` on every local secret artifact; GitHub API confirmed repo visibility; local `.env`/`deploy/.env` secret-strength checked without printing values.
- **Gates:** `make test` / `make test-judging` / `make web-test` / `make web-check` / `make audit` all run on this tree (results in §3).
- **C1/M2 proofs:** staging order, dir permissions (0777 run root, no sticky bit; `create_dir_all` intermediates), seccomp allowance of `symlink`/`rename`/`mkdir`/`unlink`, wrapper redirect semantics, files-mode arbitrary-bytes validation, and worker-as-root all read from source; the sqlx URL-parse failure reproduced with a standalone program against sqlx 0.8.6; the Java class-extraction bug reproduced with a standalone replication of `find_public_class`.
- **L3 proof:** `(i64::MAX - 1) * 100` computed by hand → wraps to `-200` → Postgres rejects negative OFFSET.