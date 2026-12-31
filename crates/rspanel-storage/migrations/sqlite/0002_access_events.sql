CREATE TABLE IF NOT EXISTS access_events (id VARCHAR(64) PRIMARY KEY, ts BIGINT NOT NULL, host_id VARCHAR(64) NOT NULL DEFAULT 'local', kind VARCHAR(32) NOT NULL, username VARCHAR(128), source_ip VARCHAR(64), source_port BIGINT, target VARCHAR(255), result VARCHAR(16) NOT NULL, session_ref VARCHAR(128), request_id VARCHAR(64), detail_json TEXT);
CREATE INDEX IF NOT EXISTS idx_access_events_ts ON access_events (ts);
CREATE INDEX IF NOT EXISTS idx_access_events_host_kind_ts ON access_events (host_id, kind, ts);
