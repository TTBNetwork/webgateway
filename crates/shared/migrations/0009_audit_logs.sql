-- WebGateway v2 schema version 9: control-plane audit log (U-05).
--
-- One row per mutating dashboard request (and login attempt). user_id is
-- intentionally not a foreign key: service tokens have no users row, and an
-- audit trail must survive user deletion. username/role are snapshots taken
-- when the action happened.
--
-- address is the forwarded client IP (X-Forwarded-For / X-Real-IP) when
-- present. details is reserved for future publish/rollback records.

CREATE TABLE audit_logs (
    id         TEXT PRIMARY KEY,
    user_id    TEXT,
    username   TEXT NOT NULL,
    role       TEXT,
    action     TEXT NOT NULL,
    method     TEXT,
    path       TEXT,
    status     INTEGER,
    address    TEXT,
    details    JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX audit_logs_created_at_idx ON audit_logs (created_at DESC);
CREATE INDEX audit_logs_user_time_idx ON audit_logs (user_id, created_at DESC);
CREATE INDEX audit_logs_action_time_idx ON audit_logs (action, created_at DESC);
CREATE INDEX audit_logs_username_time_idx ON audit_logs (lower(username), created_at DESC);

-- Mark this schema as ready. Must be the last statement of the migration.
SELECT wg_mark_schema_version(9);
