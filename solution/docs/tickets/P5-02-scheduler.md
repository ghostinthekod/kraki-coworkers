# P5-02: Read-only scheduler

**Phase:** 5, Writes and schedules · **Status:** dropped · **Depends on:** [P4-01](P4-01-config-storage.md)
**References:** ADR 0004

> **Dropped (2026-11-14):** phase 5 builds writes with approval only (P5-01). Schedules stay a design (ADR 0004); this ticket is kept as the plan if they are picked up later.

## Goal

Scheduled runs with no requester.

## Tasks

- [ ] Cron + prompt per coworker; coworker scope; home channel only; hourly at most; pause after failures.

## Done when

- S1 and S2 pass.
