# Working on talkin

This repository is public. Keep recordings, trial reports and credentials local.
Use main for reviewed integration, short feature branches
and separate worktrees for parallel changes. Use small Conventional Commits in English.
Get an independent review by another agent and run the applicable checks before merging.
Run pnpm check, pnpm test:integration and pnpm test:e2e at the root for integration.
Document decisions in docs/adr. Keep code, comments and documentation in English.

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
