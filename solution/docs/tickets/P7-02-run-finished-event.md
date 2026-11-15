# P7-02: One `run_finished` record per production run

**Phase:** 7, Metrics · **Status:** todo · **Depends on:** [P7-01](P7-01-run-facts.md), [P3.1-01](P3.1-01-audit-log.md)
**References:** ADR 0019 (part 3), ADR 0013

## Goal

Production runs leave one content-free record each, so the platform's numbers can be counted with SQL.

## Tasks

- [ ] `RunFinished` in `coworker_core` with the fields in ADR 0019: run, setup versions, source, outcome, the four timings, tool and model counts, context pressure, tokens, stale source ids cited, proposals. No requester, no channel name, no text.
- [ ] The worker publishes it on the `AUDIT` stream when a job ends, however it ends: answer, refusal, fallback, failed, expired, timeout. Evals publish none.
- [ ] Not fail-closed: a failed publish is logged and never holds back the reply.
- [ ] `answer_ms` needs the reply's post time. The connector adds it to the job's status, or publishes a small follow-up record keyed by `run_id`; choose one and note it here.
- [ ] Auditor: a `run_metrics` table (migration), written by the existing writer, and dropped after 90 days by the retention job.
- [ ] Add `source` to `token_issued`, so follow-ups can be counted in the audit log too (research note section 8).

## Done when

- A smoke test asks Kraki one question and finds exactly one `run_metrics` row with outcome `answer` and every timing filled. A second question in the same thread gives `source = thread`.
- An expired job (worker stopped, job left to expire) gives a row with outcome `expired`.
- A test shows that no column can hold free text or a username.
