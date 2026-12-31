# 网站与反向代理模块（sites-proxy）

> 实现状态（v0.1.0 未发布）：已实现 Nginx/OpenResty 探测、静态/反向代理配置生成/校验/写入/重载与站点 CRUD/PATCH/reapply、版本备份/回滚、漂移检测、受控选项、TLS/HTTPS 跳转/ACME 挑战路径渲染、证书上传解析/私钥匹配/受管存储/绑定/删除保护与站点/证书页面；ACME HTTP-01 签发（账户密钥/ES256 JWS/HTTP-01 挑战文件/cleanup/证书落盘）、手动续期、绑定站点自动 apply、Server 后台到期前自动续期调度与 `cert_expiry` 到期告警联动已实现并通过 mock ACME 单测/服务端 IT；剩余真实 Let's Encrypt staging/生产域名验收与站点健康检查细化。

## 1. 职责与边界

- 管理宿主 Web 服务器（OpenResty 或 Nginx）的安装/状态/受管配置；创建与维护静态站点、反向代理站点；证书上传与 ACME（HTTP-01）签发/续期；查看站点日志。
- 实现位置：Agent 侧 `rspanel-sites`（配置模型、渲染、校验、reload、回滚、证书/ACME），复用 `rspanel-pkg`（安装/查版本）与 `rspanel-fs`（路径安全写文件）；Server 侧负责登记、RBAC、Job 编排、审计与 UI 展示。
- **v0.1 范围**：静态站点、反向代理、TLS（上传证书 + ACME HTTP-01）、Nginx/OpenResty 服务管理、访问/错误日志尾部。
- **主机作用域**：站点/证书/服务器状态均属于目标 `host_id`（v0.1 仅 `local`）；唯一约束按 `(host_id, name)`，同主机内域名+端口冲突校验、跨主机默认允许并软提示；API 创建必填 `host_id`、列表支持 `?host_id=`；证书/站点文件由 Agent 按自身配置解析，控制面元数据不保存证书路径/受管目录绝对路径（仅保存观察摘要）。
- **不负责 / 后续**：PHP-FPM 运行环境、伪静态规则市场、WAF/CC 防护、DNS-01（v0.2+）、CDN/证书自动部署到第三方、任意 Nginx 全文编辑器（v0.1 仅受控高级选项，原始片段编辑默认不开放）。

## 2. Web 服务器与受管目录

- 支持后端：`openresty`（优先，成熟产品常见同类后端）与 `nginx`；通过 capability 探测已安装后端、版本、配置目录、二进制、服务单元（`openresty`/`nginx`）。
- 安装：v0.1 提供“安装 Web 服务器”引导 Job（通过 `rspanel-pkg` 安装发行版仓库中的 `openresty` 或 `nginx`；不同发行版包名/可用性差异由能力探测处理；若发行版仓库无 OpenResty，默认安装 `nginx`）。安装后校验 `nginx -t` 并创建受管目录。
- 受管目录（按实际配置主文件检测 include 位置，Agent 探测并存储在配置/状态中）：
  - 配置：`/etc/nginx/conf.d/rspanel/`（Nginx）或 `/usr/local/openresty/nginx/conf/conf.d/rspanel/`（OpenResty），按站点写入 `<site_id>.conf`；主配置必须包含对应 include（安装后检查，若缺失提示并由管理员确认添加受管 include —— 修改主配置走备份/校验/回滚）。
  - 证书：`/etc/rspanel/certs/<cert_id>/fullchain.pem` 与 `privkey.pem`（目录 0700，私钥 0600 root）。
  - 备份：`/var/lib/rspanel/agent/sites/backups/<site_id>/<timestamp>/`（配置与最近版本，数量上限）。
  - ACME 挑战：受管 Web 根 `/var/www/rspanel-acme`（`[sites] acme_root`，0755 root:root），所有站点渲染均包含 `location ^~ /.well-known/acme-challenge/ { root <acme_root>; }`；Agent 签发时仅写入 `/var/www/rspanel-acme/.well-known/acme-challenge/<token>`（0644）并在成功/失败后删除；ACME 账户密钥单独存放 `/var/lib/rspanel/agent/acme/account.key`（0700 目录 / 0600 文件）。
- 站点配置只写受管目录文件；不直接修改主配置文件（受管 include 初始化除外，且需校验/回滚）。

## 3. 站点模型与配置渲染

### 3.1 站点类型（v0.1）

| 字段 | 静态站点（`static`） | 反向代理（`proxy`） |
|------|---------------------|---------------------|
| `domains` | 1..N 域名（支持 `*.example.com` 泛域名语法校验，需证书匹配） | 同左 |
| `listen_port` | 默认 80（TLS 时同时监听 443） | 同左 |
| `root_path` | 必填；用户为该主机声明的静态根路径（规范化校验、禁止空字节/控制字符；指向 `/` 等危险根时告警并要求确认） | 不适用 |
| `upstream` | 不适用 | scheme(http/https/ws/wss)、host（IP/域名，禁止解析到本机管理端口策略见安全）、port、可选 path；可支持多上游（v0.1 单上游或简单列表） |
| `ssl` | 可选；绑定证书 ID（`certificate_id`） | 同左 |
| `index` / `spa_fallback` | 静态可选 `index` 文件与 SPA fallback（`try_files ... /index.html`） | 不适用 |
| `extra` | 受控选项：`client_max_body_size`、`proxy_read_timeout`、gzip、HSTS 等白名单字段 | 同左 |

- 校验：域名格式（RFC 1123 + 通配符规则）、端口范围、上游 host 不允许控制字符/换行/空格、路径规范化、同一域名+端口冲突检查（应用层跨站点校验）、证书覆盖域名匹配（不匹配时阻止或显式允许并告警）。
- 配置渲染：在 `rspanel-sites` 用 Rust 模板（固定结构拼接，不把用户字段直接拼入指令上下文）生成完整站点配置；所有变量经过转义/校验（域名、路径、上游、header 白名单），禁止换行/分号注入。渲染结果计算 SHA-256 作为 `config_hash`。
- 生成内容示例（示意）：

```nginx
# managed by rspanel: site <id> version <n>
server {
    listen 80;
    server_name example.com www.example.com;
    # ACME challenge location (如启用)
    location ^~ /.well-known/acme-challenge/ { root /var/lib/rspanel/agent/acme; }
    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
    }
}
server {
    listen 443 ssl;
    http2 on;
    server_name example.com www.example.com;
    ssl_certificate /etc/rspanel/certs/<cert_id>/fullchain.pem;
    ssl_certificate_key /etc/rspanel/certs/<cert_id>/privkey.pem;
    ...
}
```

> 具体指令按检测到的 Nginx/OpenResty 版本兼容生成（如 `http2 on;` 旧版本用 `listen 443 ssl http2;`），在实现时封装模板分支并测试。

### 3.2 应用流程（`sites.apply` Job）

1. Server 校验 DTO/权限/主机范围/冲突 → 写 `sites` 登记（含 `host_id`，`desired_version += 1`，状态 `pending`）→ 创建 `sites.apply` Job（参数：`host_id`、site_id、期望配置快照/版本）。
2. Job 执行：Agent 接收结构化 `SiteSpec`（含 `host_id`），由 `rspanel-sites` 渲染（保证校验与回滚在 Agent 内原子完成）→ Agent 校验 → 写 staging 配置 → `nginx -t`（限定 `-c`/`-p` 指向探测到的主配置）→ 备份旧文件 → 原子替换 → `reload`（`systemctl reload` 或 `nginx -s reload`）→ 健康检查（主进程存活 + 可选对 `http://127.0.0.1:<port>` 带 Host 头探测）→ 成功返回 `{config_hash, version}`。
3. 失败：若在替换前失败不动现行配置；替换/重载后失败则恢复备份并再次 reload → 返回 `apply_failed_rolled_back`；Job 失败、`last_error` 更新、状态 `error`（或回滚成功恢复旧状态 `synced`/`drifted`）。
4. 成功：server 更新 `observed_version/config_hash/status=synced`，审计 `sites.apply` success，发布 SSE `resources: site.status`。

- **删除站点**：`sites.remove` Job → 备份当前配置 → 移除受管配置文件 → `nginx -t` + reload → 失败回滚恢复；证书与根目录默认保留，需显式确认是否删除受管根内容（不建议自动删用户数据）。
- **配置漂移检测**：Agent 定期/在被查询时比对 `observed_hash` 与磁盘实际配置哈希；不一致标记 `drifted`，UI 提示并提供“重新应用/查看差异”（v0.1 至少重新应用与错误展示）。

## 4. 证书与 ACME

- **上传证书**：接受 PEM 证书链（`fullchain`）与私钥（PKCS#8/传统 RSA/EC PEM）；解析 X.509 提取 subject/SAN/issuer/not_before/not_after；校验私钥与证书匹配（签名/公钥比对）；私钥由 Agent 写 `/etc/rspanel/certs/<id>/privkey.pem`（0600），证书 `fullchain.pem`（0644）（路径由 Agent 解析，控制面不保存绝对路径）；元数据入库（`certificates`，含 `host_id`），响应仅返回 `has_private_key` 不返回私钥；上传/替换审计。
- **ACME HTTP-01（v0.1，已实现）**：
  - 账户：Agent 首次签发时用 `openssl ecparam -name prime256v1` 生成账户密钥持久化到 `/var/lib/rspanel/agent/acme/account.key`（目录 0700/文件 0600），后续复用；默认 Let's Encrypt 生产目录 `https://acme-v02.api.letsencrypt.org/directory`，可传 staging 或自定义 HTTPS 目录 URL（`RSPANEL_ACME_ALLOW_LOCAL=1` / `[sites] acme_allow_local=true` 仅用于 loopback HTTP 测试）；需管理员填写联系邮箱并同意条款（`termsOfServiceAgreed=true`）。
  - 签发流程：`POST /api/v1/certificates/acme` 校验域名（拒绝通配符）/邮箱/目录 URL/可选 `site_id` 域名覆盖后插入 `source=acme` 证书行（`issuing`）并排队 `sites.cert_issue` Job → Agent 在 `rspanel-sites::acme` 中拉取目录、POST newAccount（ES256 JWS，`jwk` 保护头）、创建订单、逐个授权写 HTTP-01 挑战文件并 POST challenge、轮询授权（上限 30×1s）、生成 P-256 叶密钥与带 SAN 的 DER CSR、finalize、轮询订单、取回 PEM 证书链 → `parse_certificate` 校验密钥匹配与域名覆盖 → `upload_certificate` 原子写入 `/etc/rspanel/certs/<id>/fullchain.pem`(0644)/`privkey.pem`(0600)；失败立即清理挑战文件并保留旧证书元数据（续期场景）或标记 `error`（新签发）。
  - 绑定站点：签发成功且请求带 `site_id` 或已有 `site_states.certificate_id=<id>` 时，Server 对相关站点调用 `sites.apply`（SSL=true、更新 `site_states` 证书引用、写入新 `site_versions` 动作 `certificate_acme`/`certificate_renew` 并发布 `site.status`）。
  - 续期：**由 Server 后台调度器负责**（默认 24h 检查，`RSPANEL_CERT_RENEW_INTERVAL_SECS` 可调；到期前 30 天，`RSPANEL_CERT_RENEW_BEFORE_DAYS` 可调）：扫描 `source=acme && auto_renew && not_after <= cutoff` 的证书，去重（已有 queued/running/cancelling/reconciling 的 `sites.cert_issue` 任务则跳过）后创建系统 Job 并写 `certificates.auto_renew` 审计；续期成功后复用绑定站点 apply 流程；也可通过 `POST /api/v1/certificates/{id}/renew` 手动触发（校验无活动任务）。
  - 证书到期事件/告警：证书行 `not_after`/`status`（valid/expiring/expired/error/issuing）更新，告警规则 `cert_expiry` 复用既有评估与通知；`resources` SSE 发布 `certificate.status`。
- 安全：私钥与账户密钥不出 Agent 确属目录（v0.1 不提供私钥导出）；PEM 解析限制大小；`curl` 请求强制 HTTPS 且不跟随重定向、`--max-time 60`；ACME 错误与日志仅含结构化 detail，不泄露账户密钥；挑战文件 token 白名单校验并拒绝符号链接；参考测试覆盖伪造/失败清理。
- 证书替换/续期导致站点 reload 走安全模式与回滚。

## 5. Agent RPC 与能力

| 方法 | 参数要点 | 返回/说明 |
|------|----------|-----------|
| `sites.list_servers` | `{}` | 探测到的后端、版本、状态、受管目录/配置路径、是否可管理 |
| `sites.install_server` | `{ kind: "openresty"|"nginx" }`（或自动） | 安装 Job/流式；返回安装结果与能力 |
| `sites.server_action` | `{ action: "start"|"stop"|"restart"|"reload" }` | 服务控制（审计） |
| `sites.apply` | `{ site: SiteSpec, expected_version }` | `{ config_hash, version, observed }`；失败含结构化错误/回滚状态 |
| `sites.remove` | `{ site_id, remove_files?: bool }` | 移除受管配置并 reload（带回滚） |
| `sites.status` | `{ site_ids? }` | 各站点实际哈希/配置存在性/漂移检测 |
| `sites.logs` | `{ site_id, kind: "access"|"error", lines: 200 }` | 日志尾部（受管日志路径探测，读取限长） |
| `sites.cert_upload` | `{ cert_id, cert_pem, key_pem }`（经 RPC 传 PEM，大小受限） | 校验/保存/元数据；私钥不回传 |
| `sites.cert_issue` | `{ cert_id, domains, email, directory_url }` | ACME HTTP-01 签发/续期：写挑战文件→验证→拉取证书→校验落盘；返回证书元数据/账户 URL/目录 URL |
| `sites.cert_list` | `{}` | Agent 侧证书目录状态（与 DB 对账） |

- 参数中的 PEM 属于敏感数据：RPC 日志脱敏，不在错误中回显；内存使用后清零（`zeroize`）。

## 6. 浏览器 API 与事件

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/sites` / `GET /api/v1/sites/{id}` | `sites:read` | 列表/详情（支持 `?host_id=` 过滤；含 `host_id`、状态、drift、证书摘要） |
| `POST /api/v1/sites` | `sites:manage` | 创建站点并触发 `sites.apply`（必填 `host_id`；202 + Job） |
| `PATCH /api/v1/sites/{id}` | `sites:manage` | 更新期望配置并触发 `sites.apply`（202） |
| `DELETE /api/v1/sites/{id}` | `sites:manage` | 删除站点（确认字段；202 Job） |
| `POST /api/v1/sites/{id}/reapply` | `sites:manage` | 从期望配置重新应用（202） |
| `GET /api/v1/sites/{id}/logs?kind=&lines=` | `sites:read` | 日志尾部（经 Agent 读取；限长返回） |
| `GET /api/v1/sites/servers` | `sites:read` | Web 服务器能力/状态 |
| `POST /api/v1/sites/servers/install` | `sites:manage` | 安装 Web 服务器（202 Job） |
| `POST /api/v1/sites/servers/{action}` | `sites:manage` | 启动/重载/停止（202 或同步） |
| `GET /api/v1/certificates` / `POST /api/v1/certificates` | `sites:read` / `sites:manage` | 证书列表/上传（`host_id, name, cert_pem, key_pem`；列表支持 `?host_id=`） |
| `POST /api/v1/certificates/acme` | `sites:manage` | 申请 ACME HTTP-01 证书：`host_id`、`domains`、`email`、可选 `name`/`directory_url`/`auto_renew`/`site_id`；202 Job `sites.cert_issue`；审计 `certificates.issue` |
| `POST /api/v1/certificates/{id}/renew` | `sites:manage` | 手动续期既有 ACME 证书（同一 `cert_id`，无活动任务；202 Job）；审计 `certificates.renew` |
| `PATCH /api/v1/certificates/{id}` | `sites:manage` | 修改名称/自动续期等 |
| `DELETE /api/v1/certificates/{id}` | `sites:manage` | 删除证书（被站点引用时拒绝或提示） |

- 事件：`resources` topic 的 `site.status` / `cert.expiring`（低频，payload 含 `host_id`）；Job 日志走 `job` topic。
- 审计动作：`sites.create/update/delete/apply/reapply/server_install/server_action`、`certificates.upload/issue/delete`、`sites.logs_view`（可选，敏感日志访问可审计）。

## 7. 异常与边界

- Web 服务器未安装：能力提示引导安装；相关 API 固定返回 `409 dependency_missing`（可修复的前置依赖缺失）；目标主机离线返回 `503 host_offline`（带 `host_id`）；`501 not_supported` 仅用于宿主不支持。
- `nginx -t` 失败：返回含 stderr 摘要的 `config_validation_failed`；Job 失败；不改现行配置。
- reload 超时/进程未存活：自动回滚并返回 `apply_failed_rolled_back`。
- 端口/域名冲突：同主机内创建/更新前校验并返回 `409 conflict` 或 `422` 字段错误；跨主机同域名默认允许并给出冲突软提示。
- 磁盘满：写配置/证书失败回滚；返回 `insufficient_storage`。
- ACME 频率限制/域名不可达：展示 ACME 错误摘要（脱敏），允许重试；默认目录与 staging 配置提示。
- 日志文件不存在/权限：返回空并说明或错误，不导致 500。

## 8. v0.1 验收要点

- 在干净环境安装 Nginx/OpenResty，创建静态与反代站点，访问验证；配置失败自动回滚测试。
- 多站点域名/端口冲突校验；配置漂移检测与重新应用。
- [x] 上传证书匹配校验与站点启用；ACME HTTP-01 mock ACME 单测（签发/密钥复用/挑战清理/失败）与服务端 IT（API 校验/签发/绑定站点/失败/手动续期/自动续期调度/审计）；真实 Let's Encrypt staging/生产域名验证记录归入 ISSUE-024。
- 权限/审计/参数注入（域名/路径/上游/header 换行注入）测试通过；日志查看限长。
- 在三种包管理器（apt/dnf/pacman）可用的环境中至少验证安装/服务管理路径（矩阵未覆盖项记录于验收报告）。

## 9. 后续规划

- PHP-FPM 运行环境与站点类型（v0.2）；DNS-01 与更多 ACME 客户端/DNS 提供商；自定义 Nginx 片段（带校验）；证书导出/备份；OpenResty 更多组件（WAF、缓存等）；日志实时尾部（SSE）。

## 10. 多机扩展

- 站点/证书/服务器管理均以 `host_id` 为目标主机；Web 服务器探测、安装、apply/回滚、日志读取由目标主机 Agent 执行（M7+ 经 Gateway 多路复用流）。
- 同一主机内域名+端口唯一；跨主机允许相同域名（如负载均衡），创建时给出跨主机提示但不阻断；证书按主机独立管理，不共享私钥文件。
- 证书续期调度器在 server 侧按主机（当前扫描 `local`）触发 Job；所有站点/证书 API、审计、SSE 事件与 Job 携带 `host_id`；单主机离线只影响该主机操作并返回 `503 host_offline`，`/readyz` 仍为 200。
- 详细多机设计见 [multi-host.md](../multi-host.md)。

> 补充（N1 规划）：站点日志固定写入 `/var/log/nginx/rspanel-<site>-access.log` / `rspanel-<site>-error.log`（OpenResty 使用对应日志目录），由 Agent 写入 logrotate 配置轮转压缩；统一查看/下载/跟随见 [logging.md](logging.md)。

> 补充（v0.1.0）：已实现 Web 服务器受控组件安装 `components.install`（白名单 `nginx`，发行版包 `nginx`，异步 Job、systemd 启用与 `nginx -t` 校验），前端在未检测到 Nginx/OpenResty 时提供一键安装引导；默认受管目录为发行版 `conf.d`（文件前缀 `rspanel-`），现有 Nginx 直接纳管。


## 站点健康检查（ISSUE-014）

- `GET /api/v1/sites/{id}/health`（`sites:read`，目标 `local`）→ Agent `sites.health_check`（domains/listen_port/ssl_enabled）；对每个域名（`*.example.com` 探测 `www.example.com`）使用 `curl --resolve <domain>:<port>:127.0.0.1 --max-redirs 0 --max-time 5 --connect-timeout 2` 访问 `http(s)://<domain>:<port>/`，HTTPS 探测仅检查可达性（`-k`；证书有效性/续期由证书模块管理）。
- 返回 `{ok, listen_port, ssl_enabled, probes:[{domain,url,reachable,ok,status_code,latency_ms,error}], checked_at_ms}`；2xx/3xx 计为 ok；最多 10 个域名；不执行任意命令/不跟随重定向；前端站点页提供“健康检查”按钮。
