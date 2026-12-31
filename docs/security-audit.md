# 安全审查记录（ISSUE-023）

> 审查基线：v0.1.0 未发布，`develop`（插件/容器完整化之后）。
> 对应任务：[roadmap.md](roadmap.md) ISSUE-023；控制项与边界见 [security-model.md](security-model.md) §3/§4。

## 1. 审查范围与方法

本记录覆盖 security-model §4 要求的认证/RBAC/CSRF、路径与归档、命令执行与 Agent 边界、插件沙箱与宿主 ABI、SSRF/出站、UI/iframe/XSS、默认配置/密钥与依赖供应链。方法：

- 静态审查新增与高风险代码路径（`rspanel-plugin`、`rspanel-server` 插件/容器/应用源、Agent 边界、前端插件 iframe 桥）。
- 复核已有安全集成测试（`auth_it`/`security_it`/`files_it`/`containers_it`/`databases_it`/`appstore_it`/`plugins_it`/`sites_it`/`stacks_it`）并补充攻击用例。
- 本地运行 `cargo fmt/clippy/test`、文档/版本/OpenAPI 校验、`.deb` 安装与 `scripts/smoke.sh`（含 release 插件包全链路）。

## 2. 结论与已修复问题

| # | 风险点 | 发现 | 修复与测试 |
|---|--------|------|------------|
| S1 | 插件 UI ticket 签名校验 | 原字符串直接比较，非常量时间 | 改为 HMAC `verify_slice` 常量时间校验（`rspanel-plugin/src/lib.rs`）；新增错误密钥/篡改签名单测 |
| S2 | 插件包落盘目录权限 | 临时/目标版本目录可能按 umask 为 0755，同机其他用户可枚举文件名 | `write_package_files` 对临时目录、目标版本目录强制 0700，文件保持 0600（`package.rs`）；新增权限断言单测 |
| S3 | 插件 HTTP header 注入/越权 | 仅过滤 CRLF 与部分危险头，header 名称未限制 token 字符 | 新增 `valid_plugin_http_header`：RFC token 名称、禁止控制字符、拒绝 `Authorization`/Host/Content-Length 等；新增单测 |
| S4 | WASI 沙箱边界证据 | 需证明插件无法读取宿主文件/环境/参数/网络 | 示例插件新增 `sandbox_probe`（尝试读 `/etc/hostname`、`HOME`、args、TCP 连接）；运行时单测断言全部被拒绝 |
| S5 | 插件 UI iframe 桥伪造 | 校验逻辑内嵌组件，缺少可回归的伪造测试 | 抽取纯函数 `parsePluginBridgeMessage` 并新增前端 vitest：伪造 source/pluginId、重放 requestId、超长/控制字符 host_id、超大/循环消息、错误来源均拒绝 |
| S6 | 应用源 HTTPS SSRF/重定向/凭据（A3） | 仅校验 `https://` 前缀；未拦截私网/环回/链路本地/元数据 IP，未禁重定向，允许 URL userinfo，ref 未校验 | 新增 `https_git_resolve_config`：解析域名并拒绝私网/环回/链路本地/元数据地址，使用 `http.curloptResolve` 固定解析 IP 防 rebinding；`http.followRedirects=false`；`GIT_ALLOW_PROTOCOL=https`（本地测试显式允许 `file`）；拒绝 URL userinfo、校验 git ref；单测覆盖 localhost/127.0.0.1/169.254.169.254/userinfo/非法 ref |

## 3. 复核通过的既有控制

- **认证/会话/RBAC/CSRF**：Cookie `SameSite=Strict`+`HttpOnly`、CSRF 双提交校验、登录限速/锁定、角色权限与主机范围字段；`auth_it` 与 `security_it` 覆盖未认证/越权/CSRF/只读用户写入拒绝；`plugins_it` 覆盖 viewer 不可安装、权限子集校验与 capability 用户权限交集。
- **路径/归档/文件流**：`rspanel-fs` 路径规范化与受保护路径，上传/下载/压缩解压边界由 `files_it` 与 crate 单测覆盖；插件包解包仅允许普通文件、32MiB/1000 条目/16MiB 单文件限制、拒绝 `..`/绝对路径/链接/未知目录（新增恶意 tar 条目单测）。
- **命令/Agent 边界**：`rspanel-server` 不依赖宿主/容器/数据库/etc 领域 crate，所有宿主操作经 UDS Agent；Agent 校验 SO_PEERCRED；容器/数据库/站点/安全命令均使用参数数组与白名单；插件 capability 仅映射只读白名单方法并校验插件 scope 与用户权限交集。
- **插件沙箱**：wasmtime 52 Component Model；fuel + epoch 超时（默认 5s）、StoreLimits 内存（默认 64MiB）、最小默认拒绝 WASI 上下文（无 preopen/env/args，socket 地址与 DNS 默认拒绝）；trap/超限自动卸载并置 error，写系统审计与 SSE；插件包 Ed25519 签名策略（无信任根需显式确认 unsigned，配置信任根强制验签）。
- **出站/SSRF**：告警 Webhook 与 ACME 客户端已有 HTTPS/私网拦截/DNS 固定/重定向限制；插件 HTTP 仅 HTTPS、origin 授权、私网/环回/元数据拒绝、IP 固定、5s/512KiB、无重定向、危险头拒绝。
- **UI/iframe**：插件 UI 仅经 `/plugin-ui/<id>/<version>/...?ticket=` 无 Cookie 访问，ticket 绑定 user/plugin/version/host/5 分钟过期，访问时复核用户 active/`plugins:read` 与插件 enabled/version；仅托管 `ui/**`/`assets/**`；严格 CSP + `X-Frame-Options: SAMEORIGIN` + HTML `no-store` + ETag；iframe `sandbox="allow-scripts"`（无 same-origin）。
- **默认配置/密钥**：`config/*.example` 默认仅监听 `127.0.0.1:7080`、Gateway 关闭、插件运行时限制上限；master key 0600、Agent 配置 0600、插件/应用源/KV 目录模板 0750 `rspanel:rspanel`；凭据加密存储且审计/日志脱敏；`.deb` 冒烟验证安装权限与默认依赖。
- **依赖**：新增 `wasmtime 52`/`wasmtime-wasi`/`zstd`/`ed25519-dalek` 均使用宽松许可证（CI `cargo deny` 检查）；`deny.toml` 中 3 个既有临时忽略项继续跟踪（A9）。

## 4. 残余风险与后续

1. **插件同进程**：依赖 wasmtime 隔离；完全恶意插件逃逸仍影响非特权 server（不直接获 root）。独立进程/独立用户宿主列入 v0.2+ 评估。
2. **外部命令依赖**：应用源同步仍依赖系统 `git`/`openssl`（A3），本次已加协议白名单、重定向禁用与解析 IP 固定；纯 Rust 实现与完全去外部命令留待后续。
3. **真实发行版/系统 E2E**：sshd 回滚窗口、防火墙失败恢复、Nginx 构建、Docker Compose 真实宿主与 rpm/pacman 安装由 ISSUE-024 在一次性 VM/容器验证。
4. **本地 `cargo deny`**：本机未安装 `cargo-deny`，由 CI `reusable-quality.yml` 与 security workflow 执行；发布前需确认结果。

## 5. 验证命令（本地）

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --jobs 1
cargo doc --locked --no-deps --workspace
cd web && pnpm lint && pnpm typecheck && pnpm test && pnpm build && pnpm run generate-api -- --check
./packaging/build-deb.sh aarch64
sudo dpkg --force-confold -i dist/rspanel_0.1.0_arm64.deb
RSPANEL_SMOKE_PASSWORD=... bash scripts/smoke.sh
```
