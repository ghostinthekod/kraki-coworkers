#!/bin/sh
# Creates the audit database and its three roles on the existing Postgres (ADR 0013), then the
# schema. Runs as a one-shot Compose service before the auditor; safe to run again.
set -eu
: "${AUDIT_OWNER_PASSWORD:?run cargo xtask bootstrap}"
: "${AUDIT_WRITER_PASSWORD:?run cargo xtask bootstrap}"
: "${AUDIT_READER_PASSWORD:?run cargo xtask bootstrap}"

q() { psql -h postgres -U mmuser -v ON_ERROR_STOP=1 "$@"; }

for pair in "audit_owner:$AUDIT_OWNER_PASSWORD" "audit_writer:$AUDIT_WRITER_PASSWORD" "audit_reader:$AUDIT_READER_PASSWORD"; do
  role=${pair%%:*}
  pw=${pair#*:}
  if q -d mattermost -tAc "SELECT 1 FROM pg_roles WHERE rolname='$role'" | grep -q 1; then
    q -d mattermost -c "ALTER ROLE $role WITH LOGIN PASSWORD '$pw'"
  else
    q -d mattermost -c "CREATE ROLE $role WITH LOGIN PASSWORD '$pw'"
  fi
done
# The superuser needs to act as the owner to create objects owned by it.
q -d mattermost -c "GRANT audit_owner TO mmuser"

q -d mattermost -tAc "SELECT 1 FROM pg_database WHERE datname='coworker_audit'" | grep -q 1 \
  || q -d mattermost -c "CREATE DATABASE coworker_audit OWNER audit_owner"
q -d mattermost -c "REVOKE ALL ON DATABASE coworker_audit FROM PUBLIC"
q -d mattermost -c "GRANT CONNECT ON DATABASE coworker_audit TO audit_writer, audit_reader"

q -d coworker_audit -f /audit/schema.sql
echo "audit database ready"
