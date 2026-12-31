CREATE TABLE IF NOT EXISTS database_accounts (id VARCHAR(64) PRIMARY KEY, instance_id VARCHAR(64) NOT NULL, username VARCHAR(128) NOT NULL, kind VARCHAR(16) NOT NULL, database_name VARCHAR(128), privileges_json LONGTEXT, secret_id VARCHAR(64), created_at BIGINT NOT NULL);
CREATE INDEX idx_database_accounts_instance ON database_accounts (instance_id, kind);
CREATE INDEX idx_database_instances_host ON database_instances (host_id);
