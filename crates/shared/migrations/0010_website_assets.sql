-- WebGateway v2 schema version 10: per-site static assets (E-01 / P0 PR-2).
--
-- Assets are written only through the dashboard API. Gateway nodes read them
-- during configuration sync and keep them in memory. The 16 MiB per-site quota
-- is enforced transactionally by the API; a single asset is capped at the same
-- size here as a defensive constraint.

CREATE TABLE website_assets (
    website_id   TEXT NOT NULL REFERENCES websites (id) ON DELETE CASCADE,
    path         TEXT NOT NULL,
    content      BYTEA NOT NULL,
    content_type TEXT NOT NULL,
    etag         TEXT NOT NULL,
    size         BIGINT NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (website_id, path),
    CONSTRAINT website_assets_path_absolute CHECK (left(path, 1) = '/'),
    CONSTRAINT website_assets_size_range CHECK (size >= 0 AND size <= 16777216)
);

CREATE INDEX website_assets_website_idx ON website_assets (website_id);

CREATE TRIGGER website_assets_updated_at
    BEFORE UPDATE ON website_assets
    FOR EACH ROW EXECUTE FUNCTION wg_update_updated_at();

-- Asset changes bump websites.updated_at so the existing websites_updater
-- NOTIFY channel and configuration watermark pick them up.
SELECT wg_mark_schema_version(10);
