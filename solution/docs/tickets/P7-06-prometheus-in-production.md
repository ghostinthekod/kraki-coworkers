# P7-06: Live health metrics to Prometheus (production)

**Phase:** 7, Metrics · **Status:** later · **Depends on:** [P6-01](P6-01-production-path.md), [P7-01](P7-01-run-facts.md)
**References:** ADR 0019 (part 4), ADR 0014

## Goal

In production, alerts on "is something wrong right now": the queue backing up, errors spiking, the model slowing down. Not part of the local stack.

## Tasks

- [ ] The worker, gateway and connector emit OpenTelemetry metrics:
  - `gen_ai.invoke_agent.duration`, `gen_ai.execute_tool.duration` and `gen_ai.client.inference.duration`, as histograms with buckets up to 120 s;
  - `gen_ai.client.inference.usage.*` token counters;
  - a runs counter by `outcome`.
- [ ] Labels only from the fixed list in ADR 0019: `coworker`, `outcome`, `source`, `template`. Never a requester or a channel name. A test checks the label set.
- [ ] A metrics pipeline in the OTel Collector with a Prometheus exporter.
- [ ] Queue backlog from NATS (`num_pending`, `num_ack_pending` on the `workers` consumer) through `prometheus-nats-exporter`.
- [ ] Alert rules:
  - backlog growing for 10 minutes;
  - degraded-answer rate above a threshold;
  - p95 time to answer above the delayed-note time.
- [ ] **Guardrail alerts reach on-call through Alertmanager, with no personal data:**
  - the auditor exposes `coworker_security_alerts_open{kind}` (`repeat`, `spike`): how many of its alerts are open, nothing else;
  - an Alertmanager rule pages on-call when it is above 0, with a link to the alerts page;
  - the details (who, which resource, which rule) stay in the auditor, behind its sign-in.
- [ ] **Per-person rules stay in the auditor** (ADR 0014), for example "3+ refusals for one person in 24 h". Prometheus never gets a requester label. Aggregate safety signals that name no one are fine as Prometheus rules, for example injection flags across all coworkers jumping in 15 minutes.

## Done when

- A load test (`docs/research/scale-testing.md`) shows the backlog and latency in Prometheus, and the backlog alert fires when the workers are stopped.
- Three refused off-limits questions from one test user open a repeat alert in the auditor. Alertmanager then pages with the count only, and the page's link opens the alert.
