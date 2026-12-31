# 已实现功能清单（中文）

本文记录**已经实现并通过本地验收**的用户能力。结构参照成熟服务器运维面板的常见功能域：先列大功能（主机、终端文件、网站、数据库、容器、应用商店、安全、用户、日志、告警、插件、任务、设置、安装），再在每个大功能下拆成可独立验收的小特性；`[x]` 表示已实现并有本地测试/接口/安装验证。**未实现的小特性不写在本文件**，统一按相同功能域记录在 [roadmap.md](roadmap.md) 的 N1–N4 任务与功能树中，完成并验收后再移入本文件。

> 当前状态：**v0.1.0 已发布（2026-12-31）；当前开发版本 v0.1.1（未发布修订版）**。已在 Debian 12 arm64 本地完成构建、单元测试、接口验收与 `.deb` 安装；发布流水线执行 x86_64/aarch64 打包与 Debian 12 / Ubuntu 24.04 / Fedora / Arch systemd 容器安装＋冒烟＋重装 E2E（见 [ci.md](ci.md) 与 Release Actions）。

## 1. 面板总览与主机监控

- [x] 登录后仪表盘：主机名、OS、内核、架构、运行时间、CPU 核/型号
- [x] `/proc` 实时指标：CPU 使用率、负载 1/5/15m、内存/交换、磁盘容量/使用率、网络接口/速率、进程数
- [x] Agent 侧短时指标历史 + 指标区间 API；仪表盘 5 秒轮询刷新
- [x] Server 指标持久化：后台每 5 秒采集快照写入 `metric_rollups` 的 1m/5m 桶（cpu.usage_pct、mem.used_bytes、load.1m、disk.used_bytes 按挂载点），记录 count/avg/min/max/last
- [x] 指标历史查询 API 支持 `from`/`to`/`metric`/`step`（1h 内默认 1m，>24h 默认 5m 桶，最多 5000 点），无持久数据时回退 Agent 短时历史
- [x] 指标保留清理：1m 桶按 `metric_1m_days`、5m 桶按 `metric_5m_days` 在后台保留任务中删除
- [x] SSE `host` 主题广播 `host.metrics` 实时快照；仪表盘展示最近 1 小时 CPU/内存/负载 SVG 历史曲线
- [x] 主机列表/健康状态/在线离线展示（`/hosts`、`/hosts/local/health`、`/hosts/local/overview`）
- [x] 进程列表（排序/过滤/限制）与结束进程（TERM/KILL，确认参数 + 审计）
- [x] systemd 服务列表、start/stop/restart/reload/enable/disable 操作（Job + 审计），服务日志尾部
- [x] 主机离线错误映射（`503 host_offline`，含 `host_id`）与健康检查 `/healthz`、`/readyz`

## 2. 终端与文件管理

- [x] Web 终端：创建会话、Agent PTY、独立 UDS 帧流、Server WebSocket 二进制桥接、resize/close；修复会话到 Agent `stream_id` 映射与 socket 清理
- [x] 终端安全：shell 白名单（含显式配置默认 shell）与存在性校验、cwd 规范化/禁止 `/proc`/`/sys`/`/dev`/要求 root 所有且非组/全局可写、环境变量清空后仅注入受控 `TERM/LANG/HOME/USER/LOGNAME/SHELL/PATH`
- [x] 终端限制：每用户并发会话上限（`server.toml [terminal] max_sessions_per_user`）、空闲超时与最大时长（Server 1 秒检查 + Agent 本地定时器双端生效并返回退出原因）、64 KiB 输入帧上限、resize 尺寸限制、未连接会话 60 秒回收、Server 后台清理任务写审计
- [x] 终端 WebSocket 同源校验：必须携带 `Origin` 且与 `Host` 或 `public_url` 主机一致，会话绑定用户
- [x] xterm.js 终端页面，支持中英文界面与连接状态、退出/错误原因显示
- [x] 文件目录列表、隐藏/排序/分页、路径规范化与受保护路径拒绝
- [x] 文件 stat/ETag、文本读取/编辑保存、乐观锁冲突检测、原子写（保留原权限）
- [x] 流式上传：Server 分块（≤1 MiB）转发 Agent `files.upload.begin/chunk/finish/abort` 会话，临时文件原子替换、ETag 冲突检测、超限/失败/取消自动清理，不使用整文件内存缓冲
- [x] 流式下载：Agent 分块读取转发、`Range`（闭合/开放/后缀范围）、`206 Partial Content`、`Accept-Ranges`、`ETag`、`If-None-Match` → 304、无效范围 416 与 `Content-Range`
- [x] 文件新建目录、重命名、删除确认、chmod
- [x] tar.gz 归档/解压 API（`/files/archive`、`/files/extract`，拒绝路径穿越/符号链接/过多条目）与前端压缩/解压按钮
- [x] 文件路径沙箱（ISSUE-011）：Linux `openat2(RESOLVE_IN_ROOT|RESOLVE_NO_MAGICLINKS)` 解析（旧内核回退 `O_NOFOLLOW`），父目录 fd + `openat/renameat/unlinkat/fstatat` 相对操作，读写/上传/chmod/归档不跟随最终符号链接，递归删除/解压不跟随符号链接，解压逐段拒绝符号链接/`..`；上传临时文件校验 dev/ino 防替换；单元测试覆盖符号链接读写拒绝、父目录符号链接合法解析、解压 zip-slip/符号链接逃逸拒绝与递归删除不伤目标
- [x] 前端文件管理页：路径导航、查看/编辑、上传、下载、压缩/解压、新建目录、删除

## 3. 网站与反向代理

- [x] Nginx/OpenResty 探测与版本识别，受控组件安装（`components.install` nginx）与 `nginx -t` 校验
- [x] 受管站点配置目录（默认发行版 `conf.d`，文件前缀 `rspanel-`，可用 `agent.toml` 覆盖）
- [x] 静态站点与反向代理站点创建/列表/详情/修改/删除，域名/端口/上游/根目录校验，防注入；受控扩展选项（`client_max_body_size`/`proxy_read_timeout`/`gzip`/`hsts`/`spa_fallback`）
- [x] 站点配置生命周期：`PATCH` 更新并生成新版本、`reapply` 重新应用、配置备份到 `/var/lib/rspanel/agent/sites/backups/<site>/<ts>-v<n>/`、版本列表与回滚到任意历史版本（生成新版本）
- [x] 配置漂移检测：站点状态 API 调 Agent 读取实际配置哈希对比期望哈希，标记 `synced`/`drifted`/`missing` 并更新页面状态
- [x] 站点健康检查探测：`GET /api/v1/sites/{id}/health`（`sites:read`）→ Agent `sites.health_check` 使用 curl 对 `127.0.0.1:<listen_port>` 按域名/wildcard（`*.example.com` → `www.example.com`）`--resolve` + `--max-redirs 0` 探测 HTTP/HTTPS 可达性/状态码/延迟/错误（TLS 探测 `-k`，证书校验由证书模块管理），前端站点页健康检查按钮；新增单元测试与 `sites_it` 断言
- [x] 配置渲染（含 HTTP→HTTPS 跳转、ACME 挑战路径、SSL 证书路径、TLS 协议）、`nginx -t` 校验、reload；校验/重载失败自动恢复旧配置，站点元数据/状态/版本登记与审计
- [x] 证书管理：上传 PEM 证书链与私钥（大小限制、`openssl` 解析 SAN/CN、有效期/签发者/指纹、私钥与证书公钥匹配校验）、列表/改名/自动续期开关/删除；私钥仅由 Agent 写入证书目录 `0600`，API/审计不回显私钥
- [x] ACME HTTP-01：`sites.cert_issue` Job 与 `POST /api/v1/certificates/acme`（域名/邮箱/目录 URL 校验、默认 Let's Encrypt 生产目录、支持 staging/自定义配置）、`POST /api/v1/certificates/{id}/renew` 手动续期；Agent 使用 `openssl` 生成/复用 P-256 账户密钥（`/var/lib/rspanel/agent/acme/account.key` 0600）与证书密钥/CSR、ES256 JWS 账户/订单/授权/挑战流程（`curl` HTTPS-only 无重定向）、挑战文件写入受管根 `/var/www/rspanel-acme` 并在成功/失败后清理、私钥/证书校验后 0600/0644 落盘；站点配置始终包含 ACME 挑战路径；绑定站点自动切换 SSL 并重新 apply；失败保留旧证书元数据或标记 `error`
- [x] ACME 自动续期：Server 后台调度器按间隔检查 `source=acme` 且 `auto_renew=true` 的证书，到期前 30 天（可配置）创建 `sites.cert_issue` Job 并去重，续期后自动重新应用绑定站点；证书到期告警复用既有 `cert_expiry` 规则
- [x] 站点绑定证书：SSL 站点必须选择证书，校验证书域名覆盖站点域名（支持单层通配符）；被站点引用的证书禁止删除；证书状态按到期时间标记 valid/expiring/expired
- [x] 受管站点固定日志路径 `/var/log/nginx/rspanel-<site>-{access,error}.log`（OpenResty 对应目录）
- [x] Agent 维护 `/etc/logrotate.d/rspanel-nginx`（daily、compress、保留 14 份）
- [x] 站点日志通过日志中心按站点/类型查询
- [x] 站点管理页面（创建/列表/删除/缺失依赖安装引导；编辑/重新应用/状态/版本/回滚、证书选择、站点选项）；证书页面（上传/列表/删除/自动续期、ACME 申请表单/绑定站点/手动续期/Job 状态提示）

## 4. 数据库

- [x] MySQL/MariaDB、PostgreSQL、Redis 能力探测（已安装/版本/客户端/服务）与 TCP 连通性测试
- [x] 引擎安装 Job `databases.install`：apt/dnf/pacman 包映射（MariaDB/PostgreSQL/Redis）、systemd 启用启动、端口等待、管理员账号初始化（MariaDB 本地 socket 创建 TCP 管理账号；PostgreSQL 本地 `runuser -u postgres psql` 创建/更新 superuser 密码与可选 initdb；Redis 通过内置 RESP 客户端设置 `requirepass` 并 `CONFIG REWRITE`）；管理员密码加密存 `secrets`，Job 参数不含密码；失败标记 `error`
- [x] 纳管已有实例（adopt）：Agent `databases.test_auth` 验证 MySQL/PostgreSQL/Redis 管理员凭据与版本后登记 `managed=existing`；重复端口/名称冲突校验；支持启停/重启（systemd 服务状态读回）
- [x] 数据库/账号管理：MySQL/PostgreSQL 列出/创建/删除数据库（`confirm_name`）、列出/创建/删除用户（`confirm=true`）、授权/回收（权限白名单映射，PostgreSQL 含表级与默认权限）、密码重置；Redis 提供连通性/信息/密码修改与 `DBSIZE`，不开放危险清空；已创建数据库/用户登记 `database_accounts`（三后端迁移 `0006_database_accounts.sql`）
- [x] 凭据安全与揭示：实例管理员与托管用户密码均以 XChaCha20-Poly1305 加密存储（AAD 绑定实例/账号），列表/详情仅返回 `has_password`；`reveal-credential` 需 `databases:read` + `secrets:reveal`，返回 `Cache-Control: no-store` 并审计；SQL/命令通过临时 0600 defaults-extra-file、stdin SQL、`PGPASSWORD` 子进程环境或内置 RESP 协议传递，避免命令行/日志泄露；凭据验证失败映射脱敏错误
- [x] 数据库页面：引擎能力、实例列表与安装/纳管表单、启停/重启/移除登记、验证管理员连接、显示管理员凭据、数据库列表/创建/删除、用户列表/创建/删除/重置密码/授权与回收表单

## 5. 容器与镜像

- [x] Docker 探测与受控安装/启用/健康校验（`components.install`；apt/dnf/pacman 包映射；不覆盖已有 `daemon.json`）
- [x] Docker 首次安装写入默认日志轮转配置（`json-file`，`max-size=10m`，`max-file=3`）
- [x] 容器列表与 start/stop/restart/pause/unpause/kill/remove Agent 能力，前端启停/重启
- [x] 镜像列表 API 与页面
- [x] 容器日志查询（`docker logs`，tail/timestamps/关键字）与日志中心 Tab
- [x] 容器详情（脱敏 inspect：状态/重启次数/labels/mounts）与资源统计快照（CPU/内存/网络/块 IO/PIDs）
- [x] 容器 exec 终端：`POST /api/v1/containers/{id}/exec`（`containers:manage` + `terminal:use`、CSRF、并发上限、审计、`host_id` 校验）→ Agent `terminal.open(container_id)` 经 `docker exec -it <id> sh|bash` PTY，复用终端 WS 桥接与关闭/超时回收；前端容器页内嵌 xterm exec 面板
- [x] 容器删除（`DELETE /api/v1/containers/{id}` 强制 `confirm=true`、可选 `force`，容器引用/不存在结构化错误，审计）
- [x] 镜像拉取 Job（`POST /api/v1/images/pull`，受控镜像引用校验、202 Job + SSE/审计，Job 结果脱敏截断输出）、镜像删除（`DELETE /api/v1/images/{image}` 需确认，被引用返回 409 conflict）、悬空镜像清理（`POST /api/v1/images/prune` 需确认）
- [x] Docker 网络/卷管理：`GET/POST /api/v1/networks`、`DELETE /api/v1/networks/{id}?confirm=true`（内置 bridge/host/none 保护、使用中冲突 409）、`GET/POST /api/v1/volumes`、`DELETE /api/v1/volumes/{name}?confirm=true`（确认失败 400、使用中冲突 409）；Agent 全部为白名单参数
- [x] Docker daemon 受控配置：`GET/POST /api/v1/containers/daemon-config` 仅管理 `registry-mirrors`（仅 https URL）/`json-file` 日志轮转 `max-size`/`max-file`/`live-restore`，读取时只返回受管字段（不暴露 `auths` 等敏感配置）；应用需 `confirm=true`，备份旧文件（0600、目录 0700）→ 保留原文件权限原子写入 → `systemctl restart docker` → 失败自动回滚并返回 `apply_failed_rolled_back`；审计
- [x] 镜像仓库凭据：`POST /api/v1/containers/registries/login`（密码经 `--password-stdin` 传入，不经命令行/日志/审计/响应，需 CSRF，审计不含密码）与 `POST /api/v1/containers/registries/logout`；Agent 以受控 registry 主机名校验
- [x] 共享纯契约模块 `rspanel-proto::container_contract`（容器/镜像/资源名/registry 校验）与 `database_contract`（引擎归一化/标识符/密码/授权校验）供 server 与 Agent 领域 crate 共用，避免双端规则漂移；前端容器页扩展为完整资源管理（stats/详情/exec/删除、镜像拉取删除清理、网络/卷创建删除、daemon 配置表单、registry 登录/退出、全部中英文案）
- [x] 容器页面缺失 Docker 时一键安装引导

## 6. 应用商店与 Compose

- [x] Shared declarative stack validation crate (`rspanel-stack`): manifest variable schema/type/range/length/pattern validation, restricted `{{ var }}` template rendering with YAML-context escaping, Compose security allowlist (no build/privileged/cap_add/devices/host network/host binds/docker.sock)
- [x] Compose Stack lifecycle via Agent (`containers.stacks.list/status/apply/up/down/restart/remove/logs`): managed root `/opt/rspanel/stacks/<stack_id>/` (`[stacks] root` configurable), `compose.yaml`/`.env` 0600/`meta.json`, backups, `docker compose config` validation, pull + up, rollback of previous files on apply failure, compose-hash drift detection
- [x] Stack API/页面：`GET/POST /api/v1/app-stacks`、`GET/DELETE /api/v1/app-stacks/{id}`、`actions`（up/down/restart/reapply Job）、`logs`；自定义 Compose 部署校验（拒绝危险配置）；前端 Stack 列表/状态/操作/日志/卸载
- [x] 应用安装闭环：锁定已信任 active 快照与模板哈希 → 校验变量/min_rspanel_version → secret 加密存 `secrets`（AAD 绑定 stack/key，Job 参数/日志不含明文）→ 渲染 Compose（secret 仅写 Agent `.env` 0600，Compose 使用 `${RSPANEL_SECRET_<key>}`）→ `app-stack.apply` Job → 登记 `app_stacks`/`app_stack_variables`；支持安装、升级（仅同源同应用更高 semver，保留已有变量/secret，新必填变量补填，失败自动回滚旧版本/变量）与卸载（默认保留数据，删除卷需确认名称）
- [x] 应用商店多源基础：官方源种子（`DingWH03/rspanel-appstore` + 固定 Ed25519 指纹）；自定义 Git HTTPS 源增删改/启停；`app-store.sync` Job（受限 Git 拉取、固定 commit 快照、索引/文件 SHA-256、Ed25519 签名或 TOFU 待信任、allow_unsigned 显式模式，失败保留旧快照）；源缓存目录与不可变快照
- [x] 应用商店增强：私有 Git HTTPS 源凭据（用户名/密码或 token 加密存 `secrets`，AAD `app_source:<id>:auth`，同步时临时 0700 askpass 脚本只通过受限环境注入，禁用 credential helper/终端提示，错误信息脱敏，审计/DTO/日志不回显）；`auto_sync` 后台调度器按源间隔（`RSPANEL_APPSTORE_AUTO_SYNC_TICK_SECS` 默认 300s，环境可调）创建 `app-store.sync` Job、防同源并发重复；旧快照/目录保留清理（每源保留 active/awaiting_trust/被 stack 引用及最近 `RSPANEL_APPSTORE_SNAPSHOT_KEEP` 个，默认 2，清理 DB 与缓存目录）；前端源表单/凭据设置与清除
- [x] 应用商店目录 API/页面：跨已信任源查询/搜索/分类、应用详情（版本/manifest/README）、来源/签名状态展示；源管理/同步/TOFU 指纹确认/安装/升级界面；目录卡片展示校验快照图标（Agent 无关，仅白名单 `icon.*`，`apps:read`、失败回退首字母）、deprecated 标记与按签名状态分级风险边框；卡片为键盘可达按钮
- [x] 前端统一对话框：`confirmDialog`/`promptDialog` 替换全部浏览器原生 `confirm`/`prompt`（删除/卸载/重置密码/危险配置等），支持焦点陷阱、Esc/遮罩关闭与焦点恢复、`aria-modal`、危险操作默认聚焦取消、`focus-visible` 与 `prefers-reduced-motion`
- [x] 应用商店数据库：`app_sources`、`app_source_snapshots`、`app_catalog_cache`、`app_stacks` 扩展与 `app_stack_variables` 三后端迁移；`schema_migrations` 版本化幂等迁移；审计 `app_sources.*`、`apps.install/upgrade/uninstall`、`stacks.apply/down/restart/remove`

## 7. 安全与防火墙

- [x] 防火墙后端探测（UFW/firewalld）与统一结构化规则模型（action/protocol/port 或范围/source CIDR/interface/comment、默认入站策略、版本哈希）
- [x] 防火墙规则应用：参数白名单校验、未放行当前 SSH 端口时要求确认（`confirmation_required`）、快照写入 `/var/lib/rspanel/agent/security/backups/firewall/`、应用后读回验证，失败自动回滚并返回 `apply_failed_rolled_back`
- [x] 防火墙启用/停用：二次确认（`confirm=true`）、快照与状态读回校验、失败恢复原状态；UFW 与 firewalld 命令参数数组调用
- [x] SSH 加固白名单选项：`port`/`password_authentication`/`permit_root_login`/`pubkey_authentication`/`max_auth_tries`/`permit_empty_passwords`/`allow_tcp_forwarding`/`x11_forwarding`；受管片段 `/etc/ssh/sshd_config.d/99-rspanel.conf`，自动补 `Include`、`sshd -t` 校验、`systemctl reload ssh/sshd`
- [x] SSH 延迟确认与自动回滚：待确认事务持久化 `/var/lib/rspanel/agent/pending/<operation_id>.json`（旧配置、新片段哈希、一次性 token 哈希、过期时间）；默认 60 秒窗口（10–600 秒可配）；确认需 token + 当前片段哈希校验；超时、reload 失败或 Agent 重启后由本地定时器自动恢复并记录结果；SSE `ssh.pending_confirm` 仅推送元数据不含 token
- [x] fail2ban 管理：安装/服务/版本/jail/封禁 IP 状态；受管配置 `/etc/fail2ban/jail.d/99-rspanel.local`（`enabled`/`maxretry`/`bantime`/`findtime` 白名单、保留其他 section、reload 失败自动回滚）；IP 校验解封；`fail2ban` 组件 Job 安装（apt/dnf/pacman 映射）
- [x] 安全基线检查 7 项：防火墙启用、SSH root 登录、密码认证、SSH 端口、MaxAuthTries、空密码、fail2ban，并给出修复建议
- [x] 安全接口权限 `security:read`/`security:manage`、关键变更成功/失败审计、`resources` SSE 安全事件、安全中心页面（规则编辑/应用/启停、SSH 表单与倒计时确认、fail2ban jail/解封、基线表格）
- [x] 登录与 SSH 连接监视事件（见第 10 节日志与监视）

## 8. 用户、认证与权限

- [x] 首次初始化 setup token（`rspanel-ctl setup-token`）与公开初始化状态接口
- [x] 登录/登出/当前用户/CSRF token 接口；Argon2id 密码哈希；HttpOnly/SameSite=Strict 会话 Cookie
- [x] 绝对/空闲会话过期，会话撤销（reset-admin/禁用用户）
- [x] 内置角色 `super_admin`/`operator`/`viewer`，自定义角色创建，权限白名单校验
- [x] 用户 CRUD、禁用/启用、重置密码、离线 `rspanel-ctl reset-admin`
- [x] 权限包含主机/文件/站点/数据库/容器/应用/安全/用户/审计/告警/插件/设置/日志等；`logs:read`、`logs:manage` 已生效
- [x] 个人资料修改（显示名/邮箱）、密码修改（需当前密码，撤销其他会话）
- [x] 会话列表、撤销其他会话、退出全部会话
- [x] 登录限速与账户锁定：同 IP+用户名 5 分钟最多 10 次失败（429 `rate_limited`）；连续 5 次密码失败锁定 15 分钟（429 `account_locked`），成功登录重置计数
- [x] API Token：创建（一次返回 `rsp_<id>_<secret>` 明文，仅存 SHA-256 哈希）、列表、撤销；默认只读 scope（`*:read`），可显式申请创建者已有权限子集；Bearer 认证（无需 CSRF，按用户权限 ∩ token scopes 生效）；使用时间更新
- [x] TOTP 双因素认证：`POST /auth/totp/setup`（密码确认，生成 20 字节密钥并以 XChaCha20-Poly1305 + 用户主密钥加密存 `secrets`，返回 otpauth URL）、`POST /auth/totp/enable`（验证 6 位码后启用并一次性返回 8 个恢复码，仅存哈希）、`POST /auth/totp/disable`（密码 + TOTP/恢复码）
- [x] TOTP 登录校验：6 位码 30 秒窗口 ±1 step、同一步防重放、恢复码一次性消耗；缺失返回 `401 totp_required`，错误返回 `401 invalid_totp` 并计入失败限速/锁定
- [x] 登录/登出/失败/密码/资料/会话/Token/TOTP 操作写审计；API Token 审计记录 `actor_type=api_token`
- [x] 登录/登出/失败事件记录到审计与 `access_events`

## 9. 任务中心与实时事件

- [x] 持久化 Job 表与调度器：队列领取、状态（queued/running/cancelling/cancelled/succeeded/failed/reconciling）、按 kind 并发限额（默认 2，容器拉取/证书签发/栈等 2，app-store.sync 1，服务操作 4）与同主机同目标串行、全局并发 8
- [x] 全局变更请求幂等：`Idempotency-Key` 中间件按用户+方法/路由/查询+key 缓存首次响应 24h，同键不同请求体返回 `409 idempotency_conflict`，5xx 不缓存，后台清理过期键
- [x] 服务操作与组件安装通过 Job 执行；Agent 调用带 `operation_id`/`fencing_token`；Agent 操作记录（0600 原子写）校验参数哈希与 fencing token 单调性，旧 token 返回 `stale_operation`，重复操作重放首次成功/失败结果或返回 `operation_conflict`，`operations.status/list` 过滤非法/临时文件
- [x] Job 取消 API（创建者或 `host:manage`；queued 直接取消，running 置 cancelling 并在步骤结束后取消；审计）
- [x] 启动恢复：未完成 running/cancelling 任务转 reconciling，经 Agent `operations.status` 对账终态
- [x] Job 日志表、日志追加与截断查询、Job 详情/日志页面
- [x] Job SSE 事件：`job.created`、`job.started`、`job.progress`、`job.log`、`job.finished`
- [x] SSE 网关：主题白名单与权限校验、`host_id` 过滤、`Last-Event-ID` 历史重放（512 条环形缓冲）、Lagged 时 `stream.overflow` 事件、15s 心跳
- [x] 前端任务中心列表/详情/日志/取消按钮

## 10. 审计、日志中心与连接监视

- [x] 审计记录/查询 API 与审计页面；认证与写操作、日志下载/清理、Job 取消写审计
- [x] 审计导出：CSV/NDJSON，支持 host/action/actor/result/时间/limit 过滤、100000 行/100 MiB 上限，导出动作写审计
- [x] SQL 保留清理后台任务（每 6 小时）：`audit_logs`（180 天）、`job_logs`（14 天）、`jobs` 终态（30 天）、`access_events`（90 天）
- [x] 面板日志固定磁盘路径：`/var/log/rspanel/{server,agent,ctl}/<name>.log`（JSON Lines）
- [x] 面板日志大小/日期轮转（20 MiB / 每日 UTC）→ gzip 归档 `archive/*.log.gz`，保留 30 天 + 归档总量上限
- [x] 日志中心 `/logs`：面板（server/agent/ctl + 级别/关键字过滤 + 归档下载）、服务（journalctl）、站点（access/error）、容器（docker logs）、Compose 栈（`docker compose logs`，按栈/服务/关键字/tail 查询）；支持当前日志下载与面板/服务/站点/容器 SSE 实时跟随
- [x] 日志实时流 `GET /api/v1/hosts/{host_id}/logs/stream`（SSE）：面板日志基于 inode+offset 游标增量读取（轮转自动 reset），服务/站点/容器 SSE 轮询去重增量推送；前端 Tab 内按过滤条件实时追加；慢连接断开清理
- [x] 日志清理联动：`logs.cleanup` 支持 `panel_archive`、`sql_retention`、`site_logs`（清理 Nginx/OpenResty 已轮转 `rspanel-*.log.*` 旧文件，保留活动 `.log`）；前端日志中心提供清理按钮
- [x] 日志中心“登录与连接”Tab：`access_events` 按类型/用户名查询；最近 7 天事件总数/失败次数/按类型计数与每日柱状图统计 API/页面；展示当前活跃 SSH 会话（`who -u` 解析：用户/tty/来源 IP/登录时间/空闲/PID）
- [x] `access_events` SQL 表：面板登录/失败/登出/初始化 + SSH 认证成功/失败/断开（`ssh_logout`，Agent 解析 journald，Server 10 秒批量拉取 + 内容哈希去重）
- [x] `rspanel-ctl setup-token`/`reset-admin` 写 ctl 固定日志与 SQL 审计（不含明文凭据）
- [x] 日志权限 `logs:read`/`logs:manage`；日志归档下载与清理写审计；路径/输出上限/脱敏校验
- [x] 日志归档清理 API（`logs.cleanup`：panel_archive / sql_retention）

## 11. 告警与通知

- [x] 告警规则 CRUD（创建/修改/启停/删除，指标阈值/事件计数/证书到期/Agent 离线四类目标校验）
- [x] 通知通道 CRUD（SMTP/Webhook）：配置校验、Webhook 危险头拒绝、SMTP 密码/Webhook secret 使用主密钥加密存 `secrets` 表且 API 仅返回 `has_password`/`has_secret`
- [x] 后台评估器（默认 15 秒，`RSPANEL_ALERT_EVAL_INTERVAL_MS` 可调）：指标阈值（含 `duration_secs` 持续窗口）、事件计数窗口、证书到期（读取 `certificates.not_after`）、Agent 离线；去重指纹含 `rule_id + host_id + target`，冷却/恢复/确认静默；手动关闭后在条件恢复前不重复触发
- [x] 通知投递：Webhook（JSON、`X-Rspanel-Event`、时间戳+body HMAC-SHA256 签名、自定义头白名单、SSRF 私网/元数据拦截与 DNS 固定、不跟随重定向、响应大小/超时限制）；SMTP（none/starttls/tls、多收件人、密码经临时 netrc 传递）、失败最多 5 次指数退避并记录每次 `alert_deliveries`
- [x] 通道测试发送 `POST /api/v1/alert-channels/{id}/test`（返回结构化结果并写审计）
- [x] 告警事件 API：状态/级别/主机/时间过滤、详情+投递记录、确认/手动关闭、全局投递列表；SSE `alerts` 主题 `alert.triggered`/`alert.acknowledged`/`alert.resolved`/`alert.delivery`，新增 `security` 主题（面板/SSH 登录成功失败与断开事件）
- [x] 告警页面：规则/通道/事件管理、通道测试、事件筛选/详情/投递、确认/关闭、SSE 自动刷新
- [x] 告警评估辅助库（比较运算、主机匹配、目标校验、fingerprint）与 5 段 cron 解析基础库

## 12. 插件系统

- [x] WASM Component Model（`wasmtime 52`）插件运行时：`rspanel:plugin@1.0.0` WIT（`init`/`handle` 导出；KV/日志/HTTP/notify/capability 导入）；fuel+epoch 超时（默认 5s/可下调）与 StoreLimits 内存上限（默认 64MiB/可下调）；最小默认拒绝 WASI 上下文（无 preopen/环境/参数/socket）；trap/超限捕获并自动卸载置 error + 系统审计 + SSE
- [x] 插件包 `.rspanel-plugin`（zstd+tar）：32MiB/1000 条目/16MiB 单文件限制、仅普通文件、路径穿越/链接/未知目录拒绝、manifest/ABI/semver/limits/UI 入口/权限词表校验；规范内容哈希 `sha256` 与 Ed25519 签名策略（信任根为空时 unsigned 必须 `confirm_unsigned=true`；配置信任根后强制验签）
- [x] 插件生命周期 API/仓储/审计：列表（manifest/declared 与 granted 权限/状态/错误/时间）、inspect、安装、升级（同 id/版本更高/新增权限必须显式授权；先加载初始化新实例再原子写入并替换，失败保留旧版本）、enable/disable/reload、PATCH permissions、卸载（`confirm=true`，默认保留 KV，`purge_data=true` 清理）；SSE `plugin.status`/`plugin.notification`；服务启动自动加载 enabled 插件
- [x] 插件 host ABI 代理：KV 配额（1MiB/10k 键/键值限制）与 SQL `plugin_kv` 仓储；notify SSE + 单次速率限制；HTTP 出站（仅 HTTPS、origin 授权、SSRF/私网/环回/元数据拒绝+IP 固定、5s、512KiB、无重定向、危险头拒绝、curl 参数数组）；capability 白名单（`rspanel-proto::capability`：host.metrics.read/containers.read/sites.read/databases.read）校验插件 scope 与调用用户权限交集、Agent 代理与 `plugins.capability_call` 插件 actor 审计（不记参数）
- [x] 插件 RPC 与审计：`POST /api/v1/plugins/{id}/rpc` 校验启用/加载/CSRF/用户权限，返回 `{status, payload}`；插件 guest 错误 422，runtime trap/超限 422 并自动禁用；`plugins.rpc` 审计
- [x] 插件 UI 沙箱：`POST /api/v1/plugins/{id}/ui-ticket` 签发 5 分钟 HMAC ticket；`GET /plugin-ui/{id}/{version}/{*path}` 无 Cookie 校验 ticket+用户 active/plugins:read+插件 enabled/version，仅托管 `ui/**`/`assets/**`，严格 CSP（frame-ancestors 'self'）、HTML no-store、ETag/304；安全头中间件允许同源 iframe；前端 `PluginsPage` 完整安装/升级/授权/权限编辑/启停/重载/卸载与 `PluginFrame`（sandbox=allow-scripts，postMessage 校验 source/pluginId/requestId/大小）桥
- [x] 工具与示例：`rspanel-ctl plugin pack|verify|keygen`；`examples/plugins/hello` 示例插件（manifest/WIT 实现/plugin.wasm/UI：ping/KV/notify/host metrics/超时 trap 测试方法）与打包产物；`rspanel-plugin` 单测、`plugins_it` 集成测试、OpenAPI 与前端生成物同步
- [x] 插件列表空状态与基础入口

## 13. 系统设置与运维

- [x] 主机工具箱：受控时区读取/设置（IANA 时区校验、`timedatectl`/`/etc/localtime` 回退、`confirm=true`、审计）、journald 占用与按天 vacuum（1-365 天确认、审计）、Docker 分类 prune（containers/images/volumes/networks 确认、审计）、发行版更新检查（apt/dnf/pacman 只读检查）与重启提示；系统信息与磁盘用量在仪表盘/工具箱展示；前端设置页工具箱卡片与权限控制

- [x] 站点名称、语言、审计/Job/日志/指标保留天数设置读取/更新（白名单 + 审计）
- [x] 系统信息接口（版本、构建、主机名、初始化状态、Agent 连通性）
- [x] 组件状态/安装 API（nginx/docker）与页面安装按钮/Job 进度
- [x] `rspanel-ctl doctor`、`export-openapi`、`version`、`setup-token`、`reset-admin`、`restore-backup`
- [x] 面板运维信息 API/设置页：bind、public_url、trusted_proxies、数据库后端、日志目录、保留策略
- [x] 面板备份下载：`POST /api/v1/system/backup/export` 生成 tar.gz（SQLite 一致性快照 `VACUUM INTO` + `manifest.json` + `config/server.toml`，明确排除 `master.key`，写审计）
- [x] 面板备份恢复 CLI：`rspanel-ctl restore-backup --file <tar.gz> --yes [--restore-config] [--force]`（校验格式/路径/大小，替换前保留当前 DB 的 `.bak-<timestamp>` 副本，支持仅 SQLite）
- [x] 升级信息 API：当前版本、发布页与升级步骤指引（离线提示，不自动联网升级）
- [x] 安全入口路径：设置中可配置 4-64 位 `[A-Za-z0-9_-]` 路径（留空关闭）；启用后 `/healthz`、`/readyz`、`/assets/*` 保持可访问，其余请求必须携带入口前缀（无前缀返回 404，入口根重定向），前缀剥离后路由/API/SPA 与静态资源正常工作；前端运行时读取注入的 base 路径适配 API/WS/下载链接
- [x] 个人资料页展示用户信息/角色/权限；中英文切换与浅/深色主题

## 14. 打包、安装与工程基础（工程交付）

- [x] 19 个 Rust workspace crate 与依赖边界；三后端迁移 SQL（SQLite 已实测，PG/MySQL schema 就绪）
- [x] OpenAPI 3.1 导出（`docs/api/openapi.json`，当前 162 条路径）与前端生成物漂移检查
- [x] React + TypeScript + Vite SPA，内嵌于 `rspanel-server`，SPA fallback 与静态缓存头
- [x] systemd 单元、`rspanel` 系统用户/组（sysusers）、tmpfiles（含 `/var/log/rspanel`）、配置模板
- [x] deb/rpm/pacman 打包脚本；本机 Debian arm64 `.deb` 安装/升级、systemd 启动、组件安装、日志中心与接口冒烟验证
- [x] `/etc/rspanel/*.toml` 升级保留、`rspanel-ctl` root 运行 SQLite 属主修复、Agent socket 0660 root:rspanel 与 SO_PEERCRED 校验
- [x] 本地质量门禁：cargo fmt/clippy/test、前端 lint/typecheck/test/build、OpenAPI 生成检查、文档链接检查、版本一致性检查

## 说明

- 未实现能力（如系统工具箱、计划任务/备份、插件 SDK/仓库、多机 M7/M8 等）不在本文件宣称；请按 [roadmap.md](roadmap.md) 的成熟产品功能分解总览与 N1–N4 任务推进，验收通过后移入本文件。
