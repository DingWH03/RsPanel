# 已实现功能清单（中文）

本文只记录**已经实现并通过本地验收**的用户能力，按“大特性 → 子特性”组织并标注首次引入版本；不保留提交哈希、测试函数名或长篇进展日志。未完成项只在 [roadmap.md](roadmap.md) 维护。

> 当前状态：**v0.1.0 未发布（M1–M5 垂直切片基线已实现）**。以下能力已在本地 Debian 12 arm64 上通过构建/单元测试/接口验收；跨发行版矩阵、跨架构打包与 E2E 仍需在 [roadmap.md](roadmap.md) 中完成。

## v0.1.0（未发布）

### 工程与核心契约
- Rust workspace 19 个 crate 与依赖边界；核心 ID/时间/权限/配置加载（拒绝未知字段）与配置模板（v0.1.0）
- 三后端迁移 SQL（SQLite/PostgreSQL/MySQL）与 SQLx `Any` 存储层；SQLite 已实测（v0.1.0）
- OpenAPI 3.1 文档导出（`rspanel-ctl export-openapi`）与前端生成类型/路径清单（v0.1.0）
- React + TypeScript + Vite 前端 SPA，内嵌于 `rspanel-server`，含中英文切换、浅色/深色主题（v0.1.0）

### 认证、会话与权限
- 首次初始化 setup token 流程（`rspanel-ctl setup-token`）、`/api/v1/auth/setup|login|logout|me|status|csrf`（v0.1.0）
- Argon2id 密码哈希、HttpOnly/SameSite=Strict 会话 Cookie、绝对/空闲会话过期、CSRF 头校验（v0.1.0）
- 内置角色 `super_admin`/`operator`/`viewer`、自定义角色创建与权限校验；用户 CRUD/禁用/重置密码（v0.1.0）
- `rspanel-ctl reset-admin` 离线密码重置（v0.1.0）

### Server ↔ Agent 本地 UDS 闭环
- Agent 仅监听 UDS `/run/rspanel/agent.sock`（0660），校验 SO_PEERCRED 允许 UID，HTTP JSON-RPC 请求/响应与 `X-Rspanel-Host-Id` 一致性校验（v0.1.0）
- 能力发现与健康检查（`/health/v1`、`host.info`、`pkg.info` 等）；变更操作写入 Agent 本地操作日志目录并支持 `operations.list/status`（v0.1.0）
- `rspanel-ctl doctor` 检查配置、master key、数据库与 Agent 连通性（v0.1.0）

### 主机监控、运维与任务
- `/proc` 主机指标采集（CPU/内存/交换/负载/磁盘/网络/进程数）与 Agent 侧短时环形历史；主机概览/健康/指标区间接口与仪表盘页面（v0.1.0）
- 进程列表/排序/搜索与 TERM/KILL（确认参数 + 审计）；systemd 服务列表/start|stop|restart|reload|enable|disable 与日志尾部（v0.1.0）
- 服务操作创建 Job 记录与日志、后台执行并广播 `job.finished` SSE 事件；任务中心页面与日志查看（v0.1.0）
- SSE `/api/v1/events` 认证事件流与心跳（v0.1.0）

### 终端与文件
- Web 终端：创建会话、Agent PTY、独立 UDS 流式帧 socket、server WebSocket 桥接二进制输入输出与 resize/close、xterm.js 页面（v0.1.0）
- 文件管理：安全路径解析、目录列表、stat/etag、读写与冲突检测、原子写入、上传/下载、mkdir/rename/remove/chmod、tar.gz 归档/解压、前端文件页面（v0.1.0）

### 站点、数据库、容器、应用与安全
- Nginx/OpenResty 探测、站点静态/反向代理配置生成/校验/写入受管 include 目录/重载，站点 CRUD 与前端页面；证书管理页面入口（v0.1.0）
- 数据库引擎能力探测（MySQL/PostgreSQL/Redis）与 TCP 连通性测试接口/页面（v0.1.0）
- Docker 探测、容器列表/启停重启（若本机安装 Docker）、镜像列表接口/页面；应用商店内置模板预览与受管 Stack 占位接口/页面（v0.1.0）
- 安全概览：防火墙/SSH/fail2ban 状态探测与基线检查接口/页面（只读；变更与自动回滚仍属 roadmap）（v0.1.0）

### 审计、告警与插件基础
- 写操作与认证事件审计记录/查询 API 与审计页面（v0.1.0）
- 告警规则/通知通道存储 CRUD 与事件查询 API/页面；告警评估与通知发送器尚未接入调度（v0.1.0）
- 插件 manifest/权限/签名策略校验、UI ticket HMAC 签发与校验库，插件列表与 UI ticket 接口/页面；WASM 运行时与安装管理未启用（v0.1.0）

### 日志中心、固定磁盘归档与登录连接监视
- 面板 `rspanel-server`/`rspanel-agent`/`rspanel-ctl` 按固定路径写入 JSON 行日志（`/var/log/rspanel/{server,agent,ctl}/`），按 20 MiB 或每日 UTC 切换，关闭文件 gzip 压缩归档到同级 `archive/`，默认保留 30 天并限制归档总量；写入失败降级 stderr 不影响服务（v0.1.0）
- 新增 `/logs` 日志中心：面板日志（server/agent/ctl、级别/关键字过滤、归档列表/下载）、systemd 服务日志（journalctl 参数化）、站点固定路径 access/error 日志、容器 `docker logs` 日志，以及“登录与连接”事件视图；新增 `logs:read`/`logs:manage` 权限与下载/清理审计（v0.1.0）
- 受管站点配置自动写入 `/var/log/nginx/rspanel-<site>-{access,error}.log`（OpenResty 对应目录）并由 Agent 维护 `/etc/logrotate.d/rspanel-nginx`（每日、gzip、保留 14 份）；Docker 首次安装保持 `json-file` 10m×3 轮转配置（v0.1.0）
- 新增 SQL 少量监视表 `access_events` 与保留清理：面板登录/登出/初始化/登录失败、SSH 认证成功/失败事件（Agent 解析 journald，Server 每 10 秒批量拉取并按内容去重写入 SQL），默认保留 90 天；`audit_logs`/`job_logs`/`jobs`/`access_events` 由后台保留任务分批清理，原始系统/站点/容器日志不写入 SQL（v0.1.0）
- `rspanel-ctl setup-token`/`reset-admin` 写入固定 `ctl` 日志与 SQL 操作审计（不记录明文令牌/密码）；`logs.cleanup` 支持受控清理面板归档或执行 SQL 保留清理（v0.1.0）

### 可选组件供应与一键安装
- 可选组件检测 API 与受控白名单安装（`nginx`、`docker`）：按发行版映射包名（apt/dnf/pacman），通过 Agent 异步 Job 安装、启用 systemd 服务并执行健康校验（`nginx -t` / `docker info`）；Docker 首次安装写入默认日志轮转 `daemon.json`（已有配置不覆盖）；前端在站点/容器/应用页面缺少依赖时显示引导安装按钮与任务进度（v0.1.0）

### 设置、打包与安装
- 系统设置读取/更新（站点名、语言、保留天数白名单与审计）与页面（v0.1.0）
- systemd 单元、sysusers、tmpfiles、deb/rpm/pacman 打包脚本与优先级/配置保留逻辑（v0.1.0）
- 本机 Debian arm64 `.deb` 安装、systemd 启动、初始化令牌、登录、仪表盘/终端/文件/站点/用户/审计/设置接口验收（v0.1.0）

## 说明

- “已实现”以可复现的本地测试/手动验证为准；仅代码合入但未完成验收的深化能力（TOTP、API Token、限流、Job 取消/恢复、告警评估发送、WASM 插件运行时、证书/ACME、数据库纳管写入、Compose/Stack 部署、SSH 加固回滚等）仍列在 roadmap 中。
