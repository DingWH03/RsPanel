# Security Policy

## 支持的版本

RsPanel 尚未发布首个实现版本。版本发布后，安全修复默认覆盖最新的次版本（`0.x` 阶段为最新 minor），更旧版本视严重程度提供升级建议。

## 报告漏洞

请**不要**在公开 Issue、讨论区或 PR 中披露漏洞细节、利用代码或真实凭据。

请通过 GitHub 仓库的 **Security → Report a vulnerability**（Security Advisories，<https://github.com/DingWH03/RsPanel/security/advisories/new>）私下报告，并尽量包含：

- 受影响版本/提交与部署方式（server 独立部署、单机/多机 Gateway、反向代理、数据库后端等）
- 漏洞类型与影响（权限提升、认证绕过、命令/模板注入、跨主机越权、敏感信息泄露等）
- 最小复现步骤、PoC 或请求样例（敏感信息脱敏）
- 已知缓解方式

维护者会在确认后与报告者协调修复和披露时间。安全模型、信任边界与已知限制见 [docs/security-model.md](docs/security-model.md)，多机扩展安全设计见 [docs/multi-host.md](docs/multi-host.md)。

## 安全基线要求

- `rspanel-server` 必须以非特权用户 `rspanel` 运行，并启用 systemd 沙箱（`NoNewPrivileges`、`ProtectSystem=strict`、最小 `ReadWritePaths` 等）。
- 本地 `rspanel-agent` 仅通过 Unix Domain Socket（`/run/rspanel/agent.sock`，`0660 root:rspanel`）通信并用 `SO_PEERCRED` 校验对端 UID；Agent 不监听任何入站 TCP 端口。
- 多机远程 Agent 仅主动出站 mTLS（TLS 1.3）连接控制面 Agent Gateway（默认 `7443`），证书绑定 `host_id`（URI SAN）并可轮换/吊销；Gateway 私钥/CA 私钥按最小权限保护（CA 私钥 root 0600），不得以共享静态口令或无 mTLS 的裸 TCP 替代。
- 默认仅监听 `127.0.0.1:7080`；面向公网必须经 HTTPS 反向代理。单控制面是机群信任根，部署者需按多机文档限制 Gateway 暴露范围与管理员权限。
- 所有写操作与敏感读取（终端、文件写、凭据揭示、主机注册/退役/升级等）必须经过 RBAC（含主机范围）校验并写入审计日志；所有宿主操作按目标 `host_id` 路由并在响应/审计/事件中携带主机上下文。
- 不得在文档、日志、审计详情或前端 DTO 中回传明文密码、私钥、API token、Gateway CA 私钥或已解密的凭据。
- 插件运行在非特权 server 进程的 WASM 沙箱中，默认无权限；能力调用须带主机范围并经授权与审计；插件 UI 使用 `/plugin-ui/<id>/<version>/...` 短期 ticket 与无同源权限的 iframe 沙箱。
