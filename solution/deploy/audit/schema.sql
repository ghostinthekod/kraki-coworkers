-- The audit log (ADR 0013): one append-only table, split by month. Run in database
-- coworker_audit by a superuser; objects are created as audit_owner. Idempotent.
--
--   audit_owner   owns everything; used only here
--   audit_writer  INSERT only (the auditor), plus ensure_partitions()
--   audit_reader  SELECT only (alert rules, the alerts page, cargo xtask audit)

SET ROLE audit_owner;

CREATE SCHEMA IF NOT EXISTS audit AUTHORIZATION audit_owner;

CREATE TABLE IF NOT EXISTS audit.event (
  event_id        uuid        NOT NULL,
  ts              timestamptz NOT NULL,
  service         text        NOT NULL,
  event           text        NOT NULL,
  run_id          text,
  trace_id        text,
  post_id         text,
  job_id          text,
  requester       text,
  coworker        text,
  config_version  integer,
  audience        text,
  tool_or_rule    text,
  resource_system text,
  resource_id     text,
  outcome         text,
  reason          text,
  detail          jsonb       NOT NULL DEFAULT '{}'::jsonb,
  PRIMARY KEY (event_id, ts)
) PARTITION BY RANGE (ts);

CREATE INDEX IF NOT EXISTS event_requester_ts ON audit.event (requester, ts);
CREATE INDEX IF NOT EXISTS event_event_ts ON audit.event (event, ts);
CREATE INDEX IF NOT EXISTS event_coworker_ts ON audit.event (coworker, ts);
CREATE INDEX IF NOT EXISTS event_run ON audit.event (run_id);

-- Rows are never changed or removed one by one. Dropping a whole month's partition (24 months
-- on) is the only way data leaves.
CREATE OR REPLACE FUNCTION audit.reject_change() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION 'audit.event is append-only: % is not allowed', TG_OP;
END $$;

DROP TRIGGER IF EXISTS no_update_or_delete ON audit.event;
CREATE TRIGGER no_update_or_delete BEFORE UPDATE OR DELETE ON audit.event
  FOR EACH ROW EXECUTE FUNCTION audit.reject_change();
DROP TRIGGER IF EXISTS no_truncate ON audit.event;
CREATE TRIGGER no_truncate BEFORE TRUNCATE ON audit.event
  FOR EACH STATEMENT EXECUTE FUNCTION audit.reject_change();

-- This month's and next month's partitions; partitions older than 24 complete months dropped.
-- Runs as the owner, so the auditor (audit_writer) may call it without owning the table.
CREATE OR REPLACE FUNCTION audit.ensure_partitions() RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = audit, pg_temp AS $$
DECLARE
  m date;
  r record;
BEGIN
  FOR i IN 0..1 LOOP
    m := (date_trunc('month', now()) + make_interval(months => i))::date;
    EXECUTE format('CREATE TABLE IF NOT EXISTS audit.%I PARTITION OF audit.event FOR VALUES FROM (%L) TO (%L)',
                   'event_' || to_char(m, 'YYYY_MM'), m, (m + interval '1 month')::date);
  END LOOP;
  FOR r IN
    SELECT c.relname FROM pg_inherits i
      JOIN pg_class c ON c.oid = i.inhrelid
      JOIN pg_class p ON p.oid = i.inhparent
      JOIN pg_namespace n ON n.oid = p.relnamespace
     WHERE n.nspname = 'audit' AND p.relname = 'event' AND c.relname ~ '^event_\d{4}_\d{2}$'
  LOOP
    IF to_date(substr(r.relname, 7), 'YYYY_MM') < (date_trunc('month', now()) - interval '24 months')::date THEN
      EXECUTE format('DROP TABLE audit.%I', r.relname);
    END IF;
  END LOOP;
END $$;

SELECT audit.ensure_partitions();

REVOKE ALL ON SCHEMA audit FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA audit FROM PUBLIC;
REVOKE ALL ON FUNCTION audit.ensure_partitions() FROM PUBLIC;
GRANT USAGE ON SCHEMA audit TO audit_writer, audit_reader;
GRANT INSERT ON audit.event TO audit_writer;
GRANT EXECUTE ON FUNCTION audit.ensure_partitions() TO audit_writer;
GRANT SELECT ON audit.event TO audit_reader;

RESET ROLE;
