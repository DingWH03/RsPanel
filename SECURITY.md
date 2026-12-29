# Security Policy

## 支持的版本

rspanel 尚未发布首个实现版本。版本发布后，安全修复默认覆盖最新的次版本（`0.x` 阶段为最新 minor），更旧版本视严重程度提供升级建议。

## 报告漏洞

请**不要**在公开 Issue、讨论区或 PR 中披露漏洞细节、利用代码或真实凭据。

请通过 GitHub 仓库的 **Security → Report a vulnerability**（Security Advisories）私下报告，并尽量包含：

- 受影响版本/提交与部署方式（server 独立部署、反向代理、数据库后端等）
- 漏洞类型与影响（权限提升、认证绕过、命令/模板注入、敏感信息泄露等）
- 最小复现步骤、PoC 或请求样例（敏感信息脱敏）
- 已知缓解方式

维护者会在确认后与报告者协调修复和披露时间。安全模型、信任边界与已知限制见 [docs/security-model.md](docs/security-model.md)。

## 安全基线要求

- `rspanel-server` 必须以非特权用户运行；`rspanel-agent` 仅通过本地 Unix Domain Socket 接受来自 server 用户的请求。
- 默认仅监听 `127.0.0.1:7080`；面向公网必须经 HTTPS 反向代理。
- 所有写操作与敏感读取（终端、文件、密钥、用户/权限变更等）必须经过 RBAC 校验并写入审计日志。
- 不得在文档、日志、审计详情或前端 DTO 中回传明文密码、私钥、API token 或已解密的凭据。
