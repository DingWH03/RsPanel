# ADR-0011: 凭据信封加密与主密钥管理

- 状态：Accepted
- 日期：2026-12-29
- 相关文档/代码：[data-model.md](../data-model.md) §3.2、[security-model.md](../security-model.md) §3.5、[modules/users-rbac.md](../modules/users-rbac.md)

## 背景

RsPanel 托管大量高价值凭据/密钥：数据库管理员密码、TLS 私钥、ACME 账户密钥、通知通道 SMTP 密码/Webhook secret、应用模板敏感变量、TOTP secret、未来备份存储凭据等。元数据库可能被备份、读取或通过 SQL 注入/日志泄露；需要加密存储、最小暴露与可轮换能力，同时保持单机零外部 KMS 依赖。

## 决策

- **主密钥**：32 字节 CSPRNG，初始化时生成于 `/var/lib/rspanel/server/master.key`（0600，owner `rspanel`）；支持配置外部密钥文件路径/环境变量（容器 secret）；不出现在 API/日志/备份自动打包中；文档强调独立备份与丢失不可恢复。
- **信封加密**：每条秘密独立随机 24 字节 nonce，使用 XChaCha20-Poly1305（AEAD）加密；`secrets` 表存 `ciphertext`、`nonce`、`key_version`、`aad`（绑定 `secret:<id>:<kind>` 防密文替换/跨记录复用）；明文仅在使用时短暂解密于内存并使用后清零（`zeroize`/`SecretString`）；`Debug` 不输出明文。
- **引用模式**：业务表保存 `*_secret_id`（如 `database_instances.admin_secret_id`、`alert_channels.config_secret_id`）或内联密文列（如 TOTP）；Job 参数与审计不存明文，仅在执行时通过 secret 引用解析。
- **展示与访问**：列表/详情 DTO 只返回 `has_password`/掩码/`secret_id`；查看/复制明文需 `secrets:reveal` 权限的独立短时接口（POST，不缓存、不记响应日志），并写审计 `secrets.reveal`；`secret` 类型表单值只写不读。
- **密钥轮换**：`key_version` 支持主密钥轮换（新写入使用新版本；后台任务按批重加密旧记录；兼容旧版本解密直至完成，完成后移除旧密钥）。v0.1 至少设计表结构与流程，工具可后续补齐。
- **传输与落盘**：Agent 与 server 之间的本地 UDS 传输不加密但仅本机受权限保护；密码字段在日志/错误中脱敏；外部命令通过受保护临时配置文件/stdin/环境变量传递，禁止命令行明文。
- **认证秘密**：用户密码使用 Argon2id（单向哈希，不需要解密）；TOTP secret 用主密钥加密；恢复码哈希；会话/API Token 只在 DB 存哈希。
- **多机 Gateway CA（ADR-0013）**：Gateway 内部 CA 私钥位于 `/etc/rspanel/gateway/ca.key`（root 0600，最小权限/隔离访问），不属于 `secrets` 表但与主密钥同为最高敏感级；Gateway 服务端与 Agent 客户端私钥均 root 0600；CA/证书需独立加密离线备份并支持轮换/吊销，丢失或泄露时按应急流程处理。

## 后果

### 正面

- 元数据库泄露（备份/文件读取）不直接暴露明文凭据；AEAD 与 AAD 绑定提高密文完整性并防替换。
- 零外部 KMS 依赖，适合单机自托管；`key_version` 支持轮换演进。
- 展示/揭示/日志脱敏规则统一，审计可追溯。

### 代价/风险

- 主密钥与 server 用户同机可读：server 进程被完全控制（或插件沙箱逃逸）时仍可解密凭据（见 [security-model.md](../security-model.md) §5）；主密钥丢失导致已存秘密不可恢复。
- 轮换需要重加密与兼容旧版本；实现/测试复杂度增加。
- 应用层加密不防拥有 `rspanel` 用户权限的攻击者读取密钥文件，只防数据库静态泄露/误备份；如未来需更强隔离，可将主密钥交由 Agent 或外部 KMS（后续 ADR）。

### 缓解

- 主密钥文件 0600 + server 沙箱（`ProtectSystem=strict`）+ 运维文档强调独立备份与权限；主密钥丢失时提供明确错误与恢复指引，不尝试绕过。
- 统一 `SecretStore` 接口封装加密/解密/轮换；测试覆盖 AAD 篡改、错误密钥版本、密文替换失败。
- 插件无法直接读取主密钥/DB；敏感操作为显式权限 + 审计 + 默认脱敏。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 明文存储（依赖数据库文件权限） | 备份/日志/误读即泄露；不满足安全基线 |
| 系统 keyring/libsecret | 服务器/无头环境不可靠；依赖桌面会话或 D-Bus 服务 |
| 外部 KMS/Vault 必须依赖 | 增加部署门槛，违背单机零依赖默认；可作为未来可选后端 |
| 仅哈希（不可逆） | 数据库密码/TLS 私钥/Webhook secret 等需要取回使用 |

## 验证

- 自动测试/检查：加解密往返、随机 nonce、AAD 不匹配/密文篡改失败、`Debug` 不含明文、轮换兼容读取、日志/审计/Job 参数脱敏断言。
- 手工/跨平台待验证项：主密钥备份/恢复演练与丢失错误提示；数据库备份文件不包含明文凭据检查。
