-- Shared upstream health observations, used by gateways to avoid sending
-- traffic to a backend that another node has already found unhealthy.
--
-- Each gateway upserts one row per (website, backend); readers ignore rows
-- older than the freshness window, so a crashed node cannot pin a backend
-- down forever. The websites foreign key cascades on site deletion.

CREATE TABLE backend_health (
    website_id  TEXT NOT NULL REFERENCES websites(id) ON DELETE CASCADE,
    backend_url TEXT NOT NULL,
    gateway_id  TEXT NOT NULL,
    healthy     BOOLEAN NOT NULL,
    checked_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (website_id, backend_url, gateway_id)
);

CREATE INDEX backend_health_checked_at_idx ON backend_health (checked_at);
CREATE INDEX backend_health_unhealthy_idx
    ON backend_health (website_id, backend_url)
    WHERE NOT healthy;

CREATE TRIGGER backend_health_updated_at
    BEFORE UPDATE ON backend_health
    FOR EACH ROW EXECUTE FUNCTION wg_update_updated_at();

SELECT wg_mark_schema_version(7);
