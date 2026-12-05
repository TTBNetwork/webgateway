-- WebGateway v2 schema version 11: two-phase TOTP binding (pending secret).
--
-- POST /api/auth/totp/bind only stages a sealed candidate secret here; the
-- existing users_client_secrets row keeps working until the user proves
-- possession of the new secret via POST /api/auth/totp/confirm. Pending rows
-- expire after ten minutes and are removed on success, on unbind and on an
-- administrator TOTP reset. The secret is sealed exactly like every other
-- secret column (enc:v1: prefix when SECRET_ENCRYPTION_KEY is set).

CREATE TABLE users_totp_pending (
    user_id    TEXT PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    secret     TEXT NOT NULL,
    attempts   INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL,
    CONSTRAINT users_totp_pending_attempts_range CHECK (attempts >= 0)
);

CREATE INDEX users_totp_pending_expires_idx ON users_totp_pending (expires_at);

-- Mark this schema as ready. Must be the last statement of the migration.
SELECT wg_mark_schema_version(11);
