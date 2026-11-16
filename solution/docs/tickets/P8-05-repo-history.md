# P8-05: `repo_history`: recent changes in one repository

**Phase:** 8, Questions from the data · **Status:** doing · **Depends on:** P1-04
**References:** [kraki-questions.md](../research/kraki-questions.md) questions 7, 17

## Goal

"When did ownership of api-gateway change, and who changed it?" and "what changed in billing recently?" need commit history. Kraki only sees the asker's own activity (`my_recent_work`) and a file's last-change date. The reorg history is in Gitea: "Update CODEOWNERS after reorg" by Noa Tanaka on 2026-07-05 for api-gateway.

## Tasks

- [x] New tool `repo_history(repo, path?)`: the newest commits (up to 20) of one repository, or of one file in it. Each has the date, the author, the first line of its message and the files it changed.
- [x] Read as the requester (`Sudo`); a repository they can't see is refused like every Gitea read.
- [x] Each commit is a source (`gitea:commit:foo/<repo>@<sha>`), so the answer can link it.
- [x] Wired like every tool: gateway mapping, the code scope, a progress label, its plain words.

## Done when

- "When did ownership of api-gateway change, and who made the change?" answers "Noa Tanaka, 2026-07-05", citing the commit.
- Eval case Q14 passes.
