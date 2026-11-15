---
status: accepted
---

# Guardrail alerts are shown on a small web page served by the auditor, not in Prometheus

ADR 0013 raises alerts when one person repeats refused attempts, or when refusals spike. It stores each alert as an `alert_sent` audit event and posts it in a private platform-admin channel. Platform admins also need one place to see the alerts as they fire, look back at earlier ones, see the events behind each, and mark them as handled.

We decided on **our own small web page, served by the `auditor`** (ADR 0013). It reads the audit database and shows nothing that isn't already there. It moves into the Keycloak web console when that's built (ADR 0004).

> **As built (phase 3.1, 2026-11-14):** as described, on port 8096. Admin accounts are `user:salt:argon2id-hash` in the secrets file; bootstrap makes `admin`. See docs/tickets/P3.1-02.

## How it works

- **Served by the auditor:** axum with plain HTML rendered on the server, reading Postgres as `audit_reader`. No front-end build and no new container.
- **Alert list:** newest first, with time, rule (repeat or spike), person, coworker, count and state (new or handled). New alerts appear without a reload: the page asks for changes every 15 seconds.
- **One alert:**
  - the audit events behind it (time, event, tool or rule, resource, outcome, reason);
  - a link to each run's trace in Langfuse (by `trace_id`);
  - for a repeat alert, the person's other alerts.
- **Handled:** a button with an optional note. It writes an `alert_handled` audit event with the admin and the note. The alert row itself never changes (ADR 0013: append-only), so the state is "handled" when such an event exists.
- **Filters:** state, rule, person, coworker, time range.
- **The Mattermost post stays** as the push notice and links to the alert on the page.

## What it shows and to whom

- **Platform admins only.** The page names people, so it's as sensitive as the admin channel.
- **v1:** reachable only on the internal Docker network and from localhost. Admins sign in with a password from the secrets file; one account per admin, so `alert_handled` records who.
- **Production:** sign-in through Keycloak (P4-03) with a `platform-admin` role, as part of the web console (ADR 0004).
- **No content**, same as the audit log: no question text, no tool results. Investigating a run means following the link to its trace, under Langfuse's own access rules.
- **Every view of an alert is itself an audit event** (`alert_viewed`), so it's clear who looked at whose refusals.

## Considered options

- **Prometheus with Alertmanager (and usually Grafana).** Rejected:
  - Prometheus stores numbers over time, not events with a person, coworker and reasons;
  - Alertmanager shows only alerts firing right now, with no history and no "handled by";
  - a requester label would mean thousands of label values, and personal data kept outside the audit rules (15 days by default).

  Three more services for data that's already in Postgres. Prometheus may come later for system health metrics (queue length, run time, model latency), which is a different need.
- **Grafana on the audit database.** Quick dashboards and tables over SQL. Not chosen: a new service under AGPL-3.0, its own users and roles, and "handled" would need writes it isn't built for.
- **Langfuse dashboards.** Rejected: Langfuse holds traces, not our audit events, and it isn't the audit record (ADR 0013).
- **Only the Mattermost admin channel.** Good for notices, but no filters, no state, and history is just scrolling. It stays as the notice.

## Consequences

- **Small and self-contained:** a few routes in the auditor, one new event type (`alert_handled`, plus `alert_viewed`), and admin accounts in the secrets file. Everything under open licences.
- **The auditor gains an HTTP port**, internal only in v1. A bug there can expose alert data to anyone who reaches it, so the port isn't published outside Compose, and sign-in is required even inside.
- **Moving into the console later** is a copy of the routes behind Keycloak. The data and the events stay the same.
- **Tests:**
  - a smoke case where 3 off-limits requests make one alert appear on the page, and "handled" records the admin;
  - a test that the page refuses requests without sign-in.
