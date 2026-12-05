-- WebGateway v2 schema version 12: website configuration history (U-05).
--
-- Every create/update/delete/rollback of a website stores a complete snapshot
-- in the same shape the dashboard exposes through GET /api/websites. The
-- history is the rollback source of truth and is written transactionally with
-- the website mutation.
--
-- website_id is intentionally not a foreign key: a delete keeps its final
-- snapshot so the operator can inspect what was removed. Rollback itself still
-- refuses to recreate a deleted site; only existing sites can be restored.
--
-- created_by holds the dashboard user id (NULL for service tokens) and is not
-- a foreign key for the same reason as audit_logs: history must survive user
-- deletion.

CREATE TABLE website_versions (
    id         TEXT PRIMARY KEY,
    website_id TEXT NOT NULL,
    snapshot   JSONB NOT NULL,
    action     TEXT NOT NULL,
    created_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT website_versions_action_check
        CHECK (action IN ('create', 'update', 'delete', 'rollback'))
);

CREATE INDEX website_versions_website_time_idx
    ON website_versions (website_id, created_at DESC);

-- Mark this schema as ready. Must be the last statement of the migration.
SELECT wg_mark_schema_version(12);
