-- WebGateway v2 schema version 8: panel follow-ups.
--
-- certificates.issuance_stage records the ACME step currently running so the
-- panel can render a step indicator instead of a single "signing" label:
--   account -> order -> challenge -> dns -> validation -> issue -> download -> done
-- issuance_stage_at is the time the step last changed. Manually uploaded
-- certificates and rows that were never claimed leave both columns NULL.
--
-- Access-log filters (status/host/remote_addr/path/website_id/header/time
-- range) need indexes for the common narrowing columns. The response status
-- already has (status, responsed_at); add the request side.

ALTER TABLE certificates
    ADD COLUMN issuance_stage TEXT,
    ADD COLUMN issuance_stage_at TIMESTAMPTZ;

CREATE INDEX access_request_logs_host_lower_time_idx
    ON access_request_logs (lower(host), requested_at DESC);

-- "invalid_host" filter: requests whose Host did not match a configured site.
CREATE INDEX access_request_logs_unmatched_time_idx
    ON access_request_logs (requested_at DESC)
    WHERE website_id IS NULL;

-- "header" filter: request headers are a JSONB object (name -> value); the
-- default jsonb_ops GIN index supports the key-existence operator ?.
CREATE INDEX access_request_logs_headers_gin
    ON access_request_logs USING GIN (headers);

-- Mark this schema as ready. Must be the last statement of the migration.
SELECT wg_mark_schema_version(8);
