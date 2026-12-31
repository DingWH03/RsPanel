# Implemented Features (English)

This file records **implemented and locally verified** user-facing capabilities. It is organized around feature domains commonly found in mature server management panels: each major feature is broken into small independently acceptable capabilities; `[x]` means implemented and verified locally. Unimplemented small items are tracked only in [roadmap.md](roadmap.md) using the same feature domains and moved here after acceptance.

> Status: **v0.1.0 released (2026-12-31); current development version v0.1.1 (unreleased patch)**. Locally verified on Debian 12 arm64 via build, unit tests, API verification and `.deb` install; the Release Actions pipeline builds x86_64/aarch64 packages and runs install + smoke + reinstall E2E in Debian 12 / Ubuntu 24.04 / Fedora / Arch systemd containers (see [ci.md](ci.md)).

## 1. Dashboard & Host Monitoring
- [x] Dashboard: hostname, OS, kernel, arch, uptime, CPU model/count
- [x] `/proc` live metrics: CPU usage, load 1/5/15m, memory/swap, disk usage, network interfaces/rates, process count
- [x] Short in-agent metric history + metric range API; dashboard 5s refresh
- [x] Server metric persistence: background collector every 5s writes 1m/5m buckets to `metric_rollups` (cpu.usage_pct, mem.used_bytes, load.1m, disk.used_bytes by mount), tracking count/avg/min/max/last
- [x] Metrics history API supports `from`/`to`/`metric`/`step` (1m bucket within 1h, 5m bucket for >24h, max 5000 points); falls back to short in-agent history when no rollups exist
- [x] Metric retention cleanup: 1m buckets by `metric_1m_days`, 5m buckets by `metric_5m_days` in background retention task
- [x] SSE `host` topic broadcasts `host.metrics` realtime snapshots; dashboard renders last-hour CPU/memory/load SVG sparklines
- [x] Host list/health/online-offline status (`/hosts`, `/hosts/local/health`, `/hosts/local/overview`)
- [x] Process list (sort/filter/limit) and kill process (TERM/KILL, confirmation + audit)
- [x] systemd service list and start/stop/restart/reload/enable/disable (Job + audit), service log tail
- [x] Offline host error mapping (`503 host_offline` with `host_id`), `/healthz` and `/readyz`

## 2. Terminal & Files
- [x] Web terminal: session create, Agent PTY, dedicated UDS framed stream, Server WebSocket binary bridge, resize/close; fixed session→Agent `stream_id` mapping and socket cleanup
- [x] Terminal security: shell whitelist (plus explicit configured default shell) with existence check, normalized cwd rejecting `/proc`/`/sys`/`/dev` and requiring root-owned non-group/world-writable dir, cleared environment with only controlled `TERM/LANG/HOME/USER/LOGNAME/SHELL/PATH`
- [x] Terminal limits: per-user concurrent session limit (`server.toml [terminal] max_sessions_per_user`), idle/max-duration timeouts enforced by both Server (1s check) and Agent local timer with exit reason, 64 KiB input frame cap, resize bounds, 60s orphan cleanup, audited Server reaper
- [x] Terminal WebSocket same-origin check: requires `Origin` matching `Host` or `public_url`; session bound to user
- [x] xterm.js terminal page with zh-CN/en UI, connection status and exit/error reason display
- [x] File listing, hidden/sort/pagination, path normalization and protected path rejection
- [x] File stat/ETag, text read/edit/save, optimistic conflict detection, atomic write preserving mode
- [x] Streaming upload: Server forwards body chunks (≤1 MiB) through Agent `files.upload.begin/chunk/finish/abort`, temp-file atomic replace, ETag conflict check, cleanup on failure/cancel/oversize, no whole-file buffering
- [x] Streaming download: Agent chunked reads, `Range` (closed/open/suffix), `206 Partial Content`, `Accept-Ranges`, `ETag`, `If-None-Match` → 304, invalid range 416 with `Content-Range`
- [x] mkdir, rename, delete confirmation, chmod
- [x] tar.gz archive/extract API (`/files/archive`, `/files/extract`, rejects traversal/symlinks/excess entries) and frontend archive/extract buttons
- [x] Filesystem path sandbox (ISSUE-011): Linux `openat2(RESOLVE_IN_ROOT|RESOLVE_NO_MAGICLINKS)` resolution with `O_NOFOLLOW` fallback on older kernels; parent-fd relative `openat/renameat/unlinkat/fstatat` operations; read/write/upload/chmod/archive refuse final symlinks; recursive delete and extraction never traverse symlinks; extraction rejects `..`/absolute entries; upload temp files verify dev/ino against replacement; unit tests cover symlink read/write denial, in-root symlink parents, zip-slip/symlink extraction rejection, and safe recursive deletion
- [x] Frontend Files page: navigation, view/edit, upload, download, archive/extract, mkdir, delete

## 3. Sites & Reverse Proxy
- [x] Nginx/OpenResty detection/version, controlled component install (`components.install` nginx) with `nginx -t`
- [x] Managed site config dir (default distro `conf.d`, `rspanel-` prefix, overridable via `agent.toml`)
- [x] Static/reverse-proxy site create/list/detail/update/delete with domain/port/upstream/root validation and injection guards; controlled options (`client_max_body_size`/`proxy_read_timeout`/`gzip`/`hsts`/`spa_fallback`)
- [x] Site lifecycle: `PATCH` update creates new version, `reapply`, config backups under `/var/lib/rspanel/agent/sites/backups/<site>/<ts>-v<n>/`, version list and rollback (recorded as new version)
- [x] Drift detection: status API asks Agent for observed config hash vs desired hash, reports `synced`/`drifted`/`missing` and updates UI
- [x] Site health probe: `GET /api/v1/sites/{id}/health` (`sites:read`) → Agent `sites.health_check` curls `127.0.0.1:<listen_port>` per domain/wildcard (wildcard probed as `www`), using `--resolve` and `--max-redirs 0` for HTTP/HTTPS reachability/status/latency/error (`-k` for TLS probe; certificate validation handled separately); Sites page health-check button; unit test and `sites_it` assertion
- [x] Render (HTTP→HTTPS redirect, ACME challenge path, SSL cert paths, TLS protocols), `nginx -t`, reload; validation/reload failure restores previous config; metadata/status/versions/audit
- [x] Certificate management: upload PEM chain+key (size limits, `openssl` SAN/CN/issuer/dates/fingerprint parsing, cert-key public key match), list/rename/auto-renew/delete; private key written by Agent only (`0600`), never echoed by API/audit
- [x] ACME HTTP-01: `sites.cert_issue` Job and `POST /api/v1/certificates/acme` (domain/email/directory validation, default Let's Encrypt production directory, staging/custom configurable), `POST /api/v1/certificates/{id}/renew` manual renewal; Agent generates/reuses P-256 account key (`/var/lib/rspanel/agent/acme/account.key` 0600) with `openssl`, builds leaf key/CSR and ES256 JWS account/order/authorization/challenge flow (`curl` HTTPS-only, no redirects), writes challenge files under `/var/www/rspanel-acme` and always cleans them up, verifies and stores certificate/key as 0644/0600; site rendering always includes the ACME challenge location; bound sites switch to SSL and are reapplied; failures keep old certificate metadata or mark `error`
- [x] ACME auto-renewal: server background scheduler scans `source=acme` + `auto_renew=true` certificates, queues deduplicated `sites.cert_issue` Jobs within 30 days of expiry (configurable), reapplies bound sites after renewal; expiry alerts reuse the existing `cert_expiry` rule
- [x] Global mutation idempotency: `Idempotency-Key` middleware caches the first response for 24h per user + method/route/query + key, returns `409 idempotency_conflict` for a different body, does not cache 5xx, and prunes expired keys in the background
- [x] Site certificate binding: SSL sites require certificate covering site domains (single-label wildcard supported); in-use certificate deletion blocked; status valid/expiring/expired by expiry
- [x] Fixed managed site log paths `/var/log/nginx/rspanel-<site>-{access,error}.log` (OpenResty equivalent)
- [x] Agent-managed `/etc/logrotate.d/rspanel-nginx` (daily, compress, 14 rotations)
- [x] Site logs queryable in Log Center by site and kind
- [x] Sites page (create/list/delete/missing-dependency install prompt; edit/reapply/status/versions/rollback, certificate select, options); Certificates page upload/list/delete/auto-renew, ACME request form/site binding/manual renewal/Job notice

## 4. Databases
- [x] MySQL/MariaDB, PostgreSQL, Redis capability detection (installed/version/client/service) and TCP connectivity test
- [x] Engine install Job `databases.install`: apt/dnf/pacman package mapping (MariaDB/PostgreSQL/Redis), systemd enable/start, port readiness wait, admin account initialization (MariaDB local socket creates TCP admin account; PostgreSQL local `runuser -u postgres psql` creates/updates superuser password and optional initdb; Redis sets `requirepass` through the built-in RESP client and runs `CONFIG REWRITE`); admin password encrypted in `secrets`, never in Job params; failures mark status `error`
- [x] Adopt existing instances: Agent `databases.test_auth` validates MySQL/PostgreSQL/Redis admin credentials and version before registering `managed=existing`; duplicate port/name checks; start/stop/restart with systemd state readback
- [x] Database/account management: MySQL/PostgreSQL list/create/drop databases (`confirm_name`), list/create/drop users (`confirm=true`), grant/revoke with whitelisted privilege mapping (PostgreSQL includes table/default privileges), password reset; Redis supports connectivity/info/password change and `DBSIZE` but no dangerous flush; created databases/users are recorded in `database_accounts` (three-backend migration `0006_database_accounts.sql`)
- [x] Credential safety and reveal: instance admin and managed user passwords are XChaCha20-Poly1305 encrypted (AAD bound to instance/account), list/detail only expose `has_password`; `reveal-credential` requires `databases:read` + `secrets:reveal`, returns `Cache-Control: no-store` and is audited; SQL/commands pass via temporary 0600 defaults-extra-file, stdin SQL, `PGPASSWORD` child environment or built-in RESP protocol to avoid command-line/log leaks; failed auth maps to sanitized errors
- [x] Database page: engine capabilities, instance list and install/adopt forms, start/stop/restart/forget, verify admin auth, reveal admin credential, database list/create/drop, user list/create/delete/reset password/grant and revoke forms

## 5. Containers & Images
- [x] Docker detection and controlled install/enable/health check (`components.install`; apt/dnf/pacman mapping; existing `daemon.json` preserved)
- [x] Docker first-install default log rotation (`json-file`, `max-size=10m`, `max-file=3`)
- [x] Container list and start/stop/restart/pause/unpause/kill/remove Agent capability; frontend start/stop/restart
- [x] Container detail (sanitized inspect: state/restart count/labels/mounts) and resource stats snapshot (CPU/memory/network/block IO/PIDs)
- [x] Container exec terminal: `POST /api/v1/containers/{id}/exec` (`containers:manage` + `terminal:use`, CSRF, concurrency limit, audit, `host_id` check) → Agent `terminal.open(container_id)` spawns `docker exec -it <id> sh|bash` PTY, reusing terminal WS bridge/close/timeout cleanup; embedded xterm exec panel on Containers page
- [x] Container removal (`DELETE /api/v1/containers/{id}` requires `confirm=true`, optional `force`, structured errors, audit)
- [x] Image pull Job (`POST /api/v1/images/pull`, validated image ref, 202 Job + SSE/audit, truncated sanitized job output), image delete (`DELETE /api/v1/images/{image}` requires confirmation, referenced image returns 409 conflict), dangling image prune (`POST /api/v1/images/prune` requires confirmation)
- [x] Docker networks/volumes: `GET/POST /api/v1/networks`, `DELETE /api/v1/networks/{id}?confirm=true` (builtin bridge/host/none protected, in-use conflict 409), `GET/POST /api/v1/volumes`, `DELETE /api/v1/volumes/{name}?confirm=true` (missing confirmation 400, in-use conflict 409); Agent calls use allowlisted arguments
- [x] Controlled Docker daemon config: `GET/POST /api/v1/containers/daemon-config` manages only `registry-mirrors` (https URLs only), `json-file` log rotation `max-size`/`max-file`, and `live-restore`; reads return only managed fields (never `auths`); apply requires `confirm=true`, backs up old file (0600, dir 0700) → atomic write preserving file mode → `systemctl restart docker` → automatic rollback with `apply_failed_rolled_back` on failure; audited
- [x] Registry credentials: `POST /api/v1/containers/registries/login` (password via `--password-stdin`, never in command line/logs/audit/response, CSRF required, audit omits password) and `POST /api/v1/containers/registries/logout`; Agent validates registry host
- [x] Shared pure contract modules `rspanel-proto::container_contract` and `database_contract` reused by server and Agent domain crates to prevent validation drift; Containers page extended to full resource management (stats/detail/exec/delete, image pull/delete/prune, network/volume create/delete, daemon config form, registry login/logout, zh/en i18n)
- [x] Containers page one-click install prompt when Docker is missing

## 6. App Store & Compose
- [x] Shared declarative stack validation crate (`rspanel-stack`): manifest variable schema/type/range/length/pattern validation, restricted `{{ var }}` template rendering with YAML-context escaping, Compose security allowlist (no build/privileged/cap_add/devices/host network/host binds/docker.sock)
- [x] Compose Stack lifecycle via Agent (`containers.stacks.list/status/apply/up/down/restart/remove/logs`): managed root `/opt/rspanel/stacks/<stack_id>/` (`[stacks] root` configurable), `compose.yaml`/`.env` 0600/`meta.json`, backups, `docker compose config` validation, pull + up, rollback of previous files on apply failure, compose-hash drift detection
- [x] Stack API/page: `GET/POST /api/v1/app-stacks`, `GET/DELETE /api/v1/app-stacks/{id}`, `actions` (up/down/restart/reapply Jobs), `logs`; custom Compose deployment validation (unsafe configs rejected); frontend stack list/status/actions/logs/uninstall
- [x] App install loop: pin trusted active snapshot and template hashes → validate variables/min_rspanel_version → encrypt secrets into `secrets` (AAD bound to stack/key; no plaintext in Job params/logs) → render Compose (secrets written only to Agent `.env` 0600; Compose uses `${RSPANEL_SECRET_<key>}`) → `app-stack.apply` Job → register `app_stacks`/`app_stack_variables`; supports install, upgrade (same source/app higher semver only, reuses existing variables/secrets, collects new required variables, rolls back old version/variables on failure) and uninstall (keeps data by default; volume deletion requires name confirmation)
- [x] App store multi-source foundation: seeded official source (`DingWH03/rspanel-appstore` + pinned Ed25519 fingerprint); custom Git HTTPS source CRUD/enable; `app-store.sync` Job (restricted Git fetch, pinned commit snapshot, index/file SHA-256, Ed25519 or TOFU awaiting-trust, explicit allow_unsigned, old snapshot kept on failure); immutable cache snapshots
- [x] App store enhancements: private Git HTTPS source credentials (username/password or token encrypted in `secrets` with AAD `app_source:<id>:auth`; sync injects via temporary 0700 askpass script and restricted environment, disables credential helpers/terminal prompts and redacts errors; never returned in DTO/audit/logs); `auto_sync` background scheduler creates `app-store.sync` Jobs per source interval (`RSPANEL_APPSTORE_AUTO_SYNC_TICK_SECS`, default 300s; adjustable) without duplicate in-flight jobs; superseded snapshot/cache retention (keep active, awaiting-trust, stack-referenced and latest `RSPANEL_APPSTORE_SNAPSHOT_KEEP` per source, default 2; removes DB rows and directories); frontend source form credential inputs plus set/clear credential actions
- [x] App catalog API/page: cross-trusted source catalog with search/category, app detail (versions/manifest/README), source/signature badges; source management/sync/TOFU fingerprint confirmation/install/upgrade UI
- [x] App catalog cards show verified snapshot icons (`GET /api/v1/app-store/snapshots/{snapshot}/apps/{app}/{version}/icon`, `apps:read`, whitelisted `icon.*` only, nosniff/CSP/private cache, first-letter fallback), deprecated badges, signature-risk borders, and keyboard-accessible card buttons
- [x] Unified accessible frontend dialogs: `confirmDialog`/`promptDialog` replace all native `window.confirm`/`window.prompt` (deletions, uninstall, password reset, dangerous config); focus trap, Esc/backdrop close, focus restore, `aria-modal`, danger default focus on cancel, `focus-visible`, and `prefers-reduced-motion`
- [x] App store schema: `app_sources`, `app_source_snapshots`, `app_catalog_cache`, extended `app_stacks` and `app_stack_variables` migrations for all backends; versioned idempotent `schema_migrations`; audit `app_sources.*`, `apps.install/upgrade/uninstall`, `stacks.apply/down/restart/remove`

## 7. Security & Firewall
- [x] Firewall backend detection (UFW/firewalld) and unified structured rule model (action/protocol/port or range/source CIDR/interface/comment, default inbound policy, version hash)
- [x] Firewall rule apply: strict validation, confirmation required when current SSH port is not allowed (`confirmation_required`), snapshot under `/var/lib/rspanel/agent/security/backups/firewall/`, read-back verification, automatic rollback on failure with `apply_failed_rolled_back`
- [x] Firewall enable/disable: explicit confirmation (`confirm=true`), snapshot and read-back verification, restore previous state on failure; UFW and firewalld commands invoked as argument arrays
- [x] SSH hardening allowlist options: `port`/`password_authentication`/`permit_root_login`/`pubkey_authentication`/`max_auth_tries`/`permit_empty_passwords`/`allow_tcp_forwarding`/`x11_forwarding`; managed fragment `/etc/ssh/sshd_config.d/99-rspanel.conf`, automatic `Include`, `sshd -t` validation, `systemctl reload ssh/sshd`
- [x] SSH delayed confirmation and auto rollback: pending transaction persisted at `/var/lib/rspanel/agent/pending/<operation_id>.json` (old config, new fragment hash, one-time token hash, expiry); default 60s window (10–600s configurable); confirm verifies token + current fragment hash; timeout, reload failure or Agent restart triggers local rollback and records result; SSE `ssh.pending_confirm` carries metadata only, never the token
- [x] fail2ban management: install/service/version/jails/banned IP status; managed config `/etc/fail2ban/jail.d/99-rspanel.local` (`enabled`/`maxretry`/`bantime`/`findtime` allowlist, preserves other sections, rolls back if reload fails); validated IP unban; `fail2ban` component Job install (apt/dnf/pacman mapping)
- [x] Security baseline with 7 checks: firewall enabled, SSH root login, password auth, SSH port, MaxAuthTries, empty passwords, fail2ban, with remediation hints
- [x] Security API permissions `security:read`/`security:manage`, success/failure audit for key mutations, `resources` SSE security events, Security Center page (rule editor/apply/toggle, SSH form with countdown confirmation, fail2ban jail/unban, baseline table)
- [x] Login and SSH connection monitoring events (see §10)

## 8. Users, Authentication & RBAC
- [x] First-run setup token (`rspanel-ctl setup-token`) and public initialization status endpoint
- [x] Login/logout/me/CSRF endpoints; Argon2id password hashing; HttpOnly/SameSite=Strict session cookie
- [x] Absolute/idle session expiry and session revocation (reset-admin/disable user)
- [x] Built-in `super_admin`/`operator`/`viewer` roles, custom role creation, permission whitelist validation
- [x] User CRUD, enable/disable, password reset, offline `rspanel-ctl reset-admin`
- [x] Permissions cover host/files/sites/databases/containers/apps/security/users/audit/alerts/plugins/settings/logs; `logs:read`/`logs:manage` active
- [x] Profile update (display name/email), password change (requires current password; revokes other sessions)
- [x] Session list, revoke other sessions, logout all
- [x] Login rate limit and account lockout: max 10 failures per IP+username per 5 min (429 `rate_limited`); 5 consecutive password failures lock account for 15 min (429 `account_locked`); success resets
- [x] API Tokens: create (one-time plaintext `rsp_<id>_<secret>`, only SHA-256 hash stored), list, revoke; default read-only scopes (`*:read`), explicit scopes must be subset of creator permissions; Bearer auth (no CSRF; effective permissions = user permissions ∩ token scopes); last-used timestamp updated
- [x] TOTP two-factor authentication: `POST /auth/totp/setup` (password confirmed, 20-byte secret encrypted with XChaCha20-Poly1305 + master key in `secrets`, returns otpauth URL), `POST /auth/totp/enable` (verify 6-digit code then enable and return 8 one-time recovery codes, hashes only stored), `POST /auth/totp/disable` (password + TOTP/recovery code)
- [x] TOTP login verification: 6-digit 30s window ±1 step, replay prevention per step, one-time recovery code consumption; missing code -> `401 totp_required`, invalid -> `401 invalid_totp` and counted by login failure limiter/lockout
- [x] Login/logout/failure/password/profile/session/token/TOTP operations audited; API Token audit records `actor_type=api_token`
- [x] Login/logout/failure events recorded in audit and `access_events`

## 9. Jobs & Realtime Events
- [x] Persistent Job table and scheduler: queue claim, states (queued/running/cancelling/cancelled/succeeded/failed/reconciling), concurrency limit (4)
- [x] Service actions and component installs execute as Jobs; Agent calls carry `operation_id`/`fencing_token`; Agent operation records (0600 atomic writes) validate params hash and monotonic fencing tokens, reject old tokens with `stale_operation`, replay first success/failure for duplicate operations or return `operation_conflict`, and `operations.status/list` ignore invalid/temp files
- [x] Job cancel API (creator or `host:manage`; queued cancels immediately, running becomes cancelling and finalizes after step; audit)
- [x] Startup recovery: unfinished running/cancelling jobs move to reconciling and reconcile via Agent `operations.status`
- [x] Job logs table, append and cursor query, job detail/logs page
- [x] Job SSE events: `job.created`, `job.started`, `job.progress`, `job.log`, `job.finished`
- [x] SSE gateway: topic allowlist + permission check, `host_id` filter, `Last-Event-ID` history replay (512-event ring), `stream.overflow` on lag, 15s heartbeat
- [x] Frontend Jobs page list/detail/logs/cancel button

## 10. Audit, Log Center & Connection Monitoring
- [x] Audit record/query API and Audit page; auth/mutations, log download/cleanup, job cancel audited
- [x] Audit export: CSV/NDJSON with host/action/actor/result/time/limit filters, 100000 rows/100 MiB caps, export action audited
- [x] Background SQL retention cleanup (every 6h): `audit_logs` (180d), `job_logs` (14d), terminal `jobs` (30d), `access_events` (90d)
- [x] Fixed-path panel logs: `/var/log/rspanel/{server,agent,ctl}/<name>.log` (JSON Lines)
- [x] Panel log size/date rotation (20 MiB / daily UTC) → gzip archive `archive/*.log.gz`, 30d + archive size cap
- [x] Log Center `/logs`: panel (server/agent/ctl + level/keyword filter + archive download), service (journalctl), site (access/error), container (docker logs); current-log download and SSE live follow
- [x] Live log stream `GET /api/v1/hosts/{host_id}/logs/stream` (SSE): panel logs read incrementally via inode+offset cursor (auto reset on rotation), service/site/container streams poll and dedupe deltas; frontend appends lines live per filter; slow clients disconnect cleanly
- [x] Cleanup linkage: `logs.cleanup` supports `panel_archive`, `sql_retention`, `site_logs` (prunes rotated `rspanel-*.log.*` files in Nginx/OpenResty dirs, keeping active `.log`); buttons in Log Center
- [x] Log Center "Logins & Connections" tab: `access_events` filter by kind/username; 7-day total/failures/by-kind and daily bar chart stats API/page; active SSH sessions (`who -u` parsed: user/tty/source IP/login time/idle/PID)
- [x] `access_events` SQL table: panel login/failure/logout/setup + SSH auth success/failure/disconnect (`ssh_logout`, Agent parses journald, Server polls every 10s with content-hash dedup)
- [x] `rspanel-ctl setup-token`/`reset-admin` write ctl file log + SQL audit (no plaintext credentials)
- [x] Log permissions `logs:read`/`logs:manage`; archive download/cleanup audited; path/size/redaction guards
- [x] Archive cleanup API (`logs.cleanup`: panel_archive / sql_retention)

## 11. Alerts & Notifications
- [x] Alert rule CRUD (create/update/toggle/delete, validation for metric_threshold/event/cert_expiry/agent_offline targets)
- [x] Notification channel CRUD (SMTP/Webhook): config validation, forbidden webhook headers rejected, SMTP password / webhook secret encrypted in `secrets` with master key and only `has_password`/`has_secret` exposed
- [x] Background evaluator (15s default, `RSPANEL_ALERT_EVAL_INTERVAL_MS` configurable): metric threshold with `duration_secs` window, event count window, certificate expiry (`certificates.not_after`), agent offline; dedup fingerprint includes `rule_id + host_id + target`, cooldown/recovery/ack suppression; manually resolved alert stays suppressed until condition recovers
- [x] Delivery: Webhook (JSON, `X-Rspanel-Event`, timestamp+body HMAC-SHA256 signature, custom header allowlist, SSRF private/metadata blocking with DNS pinning, no redirects, response/time limits); SMTP (none/starttls/tls, multiple recipients, password via temp netrc), up to 5 exponential-backoff attempts recorded per attempt in `alert_deliveries`
- [x] Channel test send `POST /api/v1/alert-channels/{id}/test` (structured result + audit)
- [x] Alert event API: status/severity/host/time filters, detail with deliveries, ack/manual resolve, global deliveries list; SSE `alerts` topic `alert.triggered`/`alert.acknowledged`/`alert.resolved`/`alert.delivery` plus new `security` topic (panel/SSH login success/failure and logout events)
- [x] Alerts page: rules/channels/events management, channel test, event filter/detail/deliveries, ack/resolve, SSE auto-refresh
- [x] Alert evaluation helper library (compare/host match/target validation/fingerprint) and 5-field cron parser foundation

## 12. Plugin System
- [x] WASM Component Model (`wasmtime 52`) plugin runtime: `rspanel:plugin@1.0.0` WIT (`init`/`handle` exports; KV/log/HTTP/notify/capability imports); fuel+epoch timeout (default 5s, lowerable) and StoreLimits memory cap (default 64MiB, lowerable); minimal default-deny WASI context (no preopens/env/args/sockets); traps/limits captured with auto-unload to `error`, system audit and SSE
- [x] `.rspanel-plugin` package (zstd+tar): 32MiB/1000 entries/16MiB per-file, regular files only, traversal/link/unknown-directory rejection, manifest/ABI/semver/limits/UI entry/permission vocabulary validation; canonical content hash `sha256` and Ed25519 signature policy (unsigned allowed with `confirm_unsigned=true` only when no trust roots; mandatory verification once roots configured)
- [x] Plugin lifecycle API/storage/audit: list (manifest/declared vs granted permissions/status/error/timestamps), inspect, install, upgrade (same id, newer version, new permissions must be explicitly granted; load+init new instance before atomic write/swap, old version kept on failure), enable/disable/reload, PATCH permissions, uninstall (`confirm=true`, KV kept unless `purge_data=true`); SSE `plugin.status`/`plugin.notification`; enabled plugins auto-loaded on server startup
- [x] Host ABI proxies: KV quota (1MiB/10k keys/key-value limits) via SQL `plugin_kv`; notify SSE with per-context rate limit; outbound HTTP (HTTPS only, origin grant, SSRF/private/loopback/metadata rejection + IP pinning, 5s, 512KiB, no redirects, dangerous header denial, curl argument array); capability allowlist (`rspanel-proto::capability`: host.metrics.read/containers.read/sites.read/databases.read) checking plugin scope + calling user permission intersection, Agent proxy with `plugins.capability_call` plugin-actor audit (no params logged)
- [x] Plugin RPC and audit: `POST /api/v1/plugins/{id}/rpc` checks enabled/loaded/CSRF/user permission and returns `{status, payload}`; guest errors 422, runtime traps/limits 422 with auto-disable; `plugins.rpc` audit
- [x] Sandboxed plugin UI: 5-minute HMAC `ui-ticket`; `GET /plugin-ui/{id}/{version}/{*path}` cookie-free validation of ticket + active user/permission + enabled plugin/version, only `ui/**`/`assets/**`, strict CSP (`frame-ancestors 'self'`), HTML no-store, ETag/304; security header middleware allows same-origin iframe; `PluginsPage` full install/upgrade/grant/edit/enable/disable/reload/uninstall and `PluginFrame` (sandbox=allow-scripts, postMessage source/pluginId/requestId/size validation)
- [x] Tooling and example: `rspanel-ctl plugin pack|verify|keygen`; `examples/plugins/hello` example plugin (manifest/WIT impl/plugin.wasm/UI: ping/KV/notify/host metrics/timeout trap methods) and packaged artifact; unit tests, `plugins_it` integration test, OpenAPI and frontend generated artifacts in sync
- [x] Plugin list empty state and navigation entry

## 13. System Settings & Operations

- [x] Host toolbox: controlled timezone read/set (IANA timezone validation, `timedatectl` with `/etc/localtime` fallback, `confirm=true`, audited), journald disk usage and vacuum by days (1-365 confirmed, audited), categorized Docker prune (containers/images/volumes/networks confirmed, audited), OS package update check (read-only apt/dnf/pacman) and reboot-required hint; system/disk info in dashboard/toolbox; Settings page toolbox card with permission-aware controls
- [x] Site name, language, audit/job/log/metric retention settings read/update (whitelist + audit)
- [x] System info API (version, build, hostname, initialization state, Agent connectivity)
- [x] Component status/install API (nginx/docker) and frontend install button/Job progress
- [x] `rspanel-ctl doctor`, `export-openapi`, `version`, `setup-token`, `reset-admin`, `restore-backup`
- [x] Panel operations info API/Settings page: bind, public_url, trusted_proxies, metadata backend, log dir, retention
- [x] Panel backup download: `POST /api/v1/system/backup/export` produces tar.gz (SQLite consistent `VACUUM INTO` snapshot + `manifest.json` + `config/server.toml`; explicitly excludes `master.key`; audited)
- [x] Panel restore CLI: `rspanel-ctl restore-backup --file <tar.gz> --yes [--restore-config] [--force]` (format/path/size validation, keeps `.bak-<timestamp>` of current DB before replacing; SQLite only)
- [x] Upgrade info API: current version, release link and upgrade step guidance (offline, no auto-upgrade)
- [x] Security entrance path: configurable 4-64 chars `[A-Za-z0-9_-]` (empty disables); when enabled `/healthz`, `/readyz` and `/assets/*` stay reachable, all other requests require the entrance prefix (missing prefix -> 404, entrance root redirects), prefix is stripped before routing/API/SPA/assets; frontend adapts API/WS/download links via injected runtime base path
- [x] Profile page with user info/roles/permissions; zh-CN/en switching and light/dark theme

## 14. Packaging, Installation & Engineering Foundation
- [x] 19-crate Rust workspace and dependency boundaries; three-backend migration SQL (SQLite verified, PG/MySQL schema ready)
- [x] OpenAPI 3.1 export (`docs/api/openapi.json`, currently 162 paths) and frontend generation drift check
- [x] React + TypeScript + Vite SPA embedded in `rspanel-server`, SPA fallback and static cache headers
- [x] systemd units, `rspanel` system user/group (sysusers), tmpfiles (including `/var/log/rspanel`), config templates
- [x] deb/rpm/pacman packaging scripts; local Debian arm64 `.deb` install/upgrade, systemd startup, component install, log center and API smoke verification
- [x] `/etc/rspanel/*.toml` upgrade preservation, `rspanel-ctl` root SQLite ownership fix, Agent socket 0660 root:rspanel + SO_PEERCRED validation
- [x] Local quality gates: cargo fmt/clippy/test, frontend lint/typecheck/test/build, OpenAPI generation check, docs link check, version consistency check

## Notes
Unimplemented capabilities (system toolbox, scheduler/backups, plugin SDK/repository, multi-host M7/M8, etc.) are tracked in [roadmap.md](roadmap.md) under the same feature domains and N1–N4 tasks, and move here only after acceptance.
