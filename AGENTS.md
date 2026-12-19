# Working on talkin

This repository is public. Keep recordings, trial reports and credentials local.
Use main for reviewed integration, short feature branches
and separate worktrees for parallel changes. Use small Conventional Commits in English.
Document decisions in docs/adr. Keep code, comments and documentation in English.

## Before opening or updating a pull request

Write focused unit tests for new or changed behavior and add a regression test
for each bug fix. Keep the default `pnpm test` suite fast and deterministic.

At the end of each change, before opening or updating a PR:

1. Run `pnpm check` at the repository root. It must pass formatting
   (`pnpm format:check`), linting (`pnpm lint`), type checks and the full
   fast test suite (`pnpm test`).
2. Launch a separate GPT Luna (`gpt-6-luna`) agent to independently review
   the final diff against `main` for bugs, regressions and missing tests.
   Resolve findings and repeat the checks and review after any edits.
3. Report the check and review results in the PR. If a required step fails
   or is unavailable, report the blocker before publishing and wait until
   the step succeeds.

Before merging, also run `pnpm test:integration` and `pnpm test:e2e` at the
repository root. These longer suites are separate from the fast PR checks.

## Finishing work

Before finishing a change, run `pnpm package` from the repository root on each
available supported platform. Verify the local release packages and keep them
out of Git. Push the feature branch and open or update a pull request targeting
`main`. Leave merging to the review process. Include the local release paths,
the PR link and check results in the final response. Explicitly report any
unbuilt platforms or blockers.

## Architecture and verification

The session manager owns session state. Keep domain logic independent of Tauri.
Use generated Rust IPC types. Never pass media samples through the webview.
Bound queues, document safety conditions on native code and release resources on exit.
Require explicit LAN consent. Never add telemetry or external signaling.
Verify native changes on Apple Silicon and Windows 11 x64. Record untested hardware
and missing measurements explicitly. Do not advance to discovery or production UI
until the Windows to Mac media prototype has met its acceptance criteria.
