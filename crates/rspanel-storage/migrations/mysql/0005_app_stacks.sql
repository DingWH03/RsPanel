ALTER TABLE app_stacks ADD COLUMN source_id VARCHAR(64);
ALTER TABLE app_stacks ADD COLUMN source_snapshot_id VARCHAR(64);
ALTER TABLE app_stacks ADD COLUMN template_manifest_sha256 VARCHAR(80);
ALTER TABLE app_stacks ADD COLUMN template_compose_sha256 VARCHAR(80);
ALTER TABLE app_stacks ADD COLUMN source_commit VARCHAR(80);
ALTER TABLE app_stacks ADD COLUMN compose_yaml LONGTEXT;
CREATE TABLE IF NOT EXISTS app_stack_variables (stack_id VARCHAR(64) NOT NULL, var_key VARCHAR(64) NOT NULL, value_json LONGTEXT, secret_id VARCHAR(64), updated_at BIGINT NOT NULL, PRIMARY KEY (stack_id, var_key));
CREATE INDEX idx_app_stack_variables_stack ON app_stack_variables (stack_id);
CREATE INDEX idx_app_stacks_host ON app_stacks (host_id);
