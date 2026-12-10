---
name: Bug report
about: Something is broken or behaves unexpectedly
title: "[bug] "
labels: bug
assignees: ''
---

<!--
Thanks for taking the time to report a bug! Prepass is a self-hosted app, so
the deployment shape matters — please fill in the environment section.

Security vulnerabilities are NOT tracked here — see docs/SECURITY.md for the
disclosure policy (report them privately, not in a public issue).
-->

## What happened

<!-- A clear, concise description of the bug. -->

## Steps to reproduce

1. Go to '...'
2. Click on '...'
3. Run '...'
4. See the error

## Expected behavior

<!-- What you expected to happen instead. -->

## Actual behavior

<!-- What actually happened. Include error messages, status codes, and
relevant log lines (API: `docker compose -f deploy/docker-compose.yml logs
api`; worker: `... logs worker`) — redact secrets/tokens. -->

## Environment

- Deployment: <!-- dev stack / production self-hosted / other -->
- Version or commit: <!-- e.g. the git commit or image tag -->
- Browser (UI bugs only): <!-- e.g. Firefox 133, Safari 18 -->
- Anything unusual about the setup: <!-- reverse proxy, gVisor
  (SANDBOX_RUNTIME=runsc), scaled workers, restored backup, ... -->

## Additional context

<!-- Screenshots, related issues, when it started (after which upgrade?),
whether it reproduces on a fresh deploy, ... -->