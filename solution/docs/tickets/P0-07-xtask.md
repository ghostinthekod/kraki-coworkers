# P0-07: Task runner: cargo xtask up, down, eval, view, redteam

**Phase:** 0, Walking skeleton and eval harness · **Status:** done · **Depends on:** [P0-01](P0-01-rust-workspace.md), [P0-04](P0-04-observability-profile.md), [P0-05](P0-05-promptfoo-suite.md), [P0-06](P0-06-eval-viewer.md)
**References:** ADR 0005

## Goal

One cross-platform entry point for everything a developer runs.

## Tasks

- [x] `up`: Foo stack + platform services (+ `--observability`), waits until healthy, prints URLs and logins.
- [x] `down` (`--volumes` to reset the seed).
- [x] `eval`: build the agent image if changed, run the promptfoo service, keep the run file, publish to Langfuse when the profile is up; exit non-zero if any trial failed.
- [x] `view`: start the viewer; `redteam generate|run` (wired now, suite filled in P2-07).
- [x] Update `README.md` with the commands.

## Done when

- On a clean checkout: `cargo xtask up --observability`, `cargo xtask eval`, `cargo xtask view` work in that order on Windows and Linux.

## Notes

- Verified on Windows only. Linux and macOS are untested.
- The viewer's default port is 15600, so it can run next to other viewers on 15500.
- `redteam` is a placeholder until P2-07.
