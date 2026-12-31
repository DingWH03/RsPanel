# ADR-0007: 应用商店采用声明式模板与受管 Compose 栈

- 状态：Accepted（应用源部分由 [ADR-0014](0014-app-store-repositories.md) 扩展：v0.1 起支持独立官方应用商店仓库与用户自定义 Git 仓库源）
- 日期：2026-12-29
- 相关文档/代码：[modules/containers-apps.md](../modules/containers-apps.md)、[modules/plugin-system.md](../modules/plugin-system.md)

## 背景

v0.1 容器与应用商店模块需要支持“一键部署常见应用”（参照成熟产品应用商店的常见能力）。若允许应用模板执行任意宿主脚本或直接写入任意 Docker 配置，会显著扩大 root Agent 的攻击面与部署不可重复性。用户同时选择了 WASM 插件系统作为扩展机制，需要明确应用模板与插件各自的边界。

## 决策

- **应用 = 受管 Compose stack**：每个应用实例对应 `app_stacks`（含 `host_id`）与目标主机 Agent 解析的受管目录（默认 `/opt/rspanel/stacks/<stack_id>/`，控制面不保存绝对路径），项目名 `rp_<stack_id>`；包含 `compose.yaml`（由模板渲染或用户导入）、`.env`（敏感值来自 secrets/权限 0600）、`meta.json`。
- **声明式模板**：模板目录含 `manifest.yaml`（id/name/version/description/icon/categories/min_rspanel_version/variables schema/ports/volumes/healthcheck/links）、`compose.yaml.tmpl`、可选 README/资源。变量类型限定 `string/number/boolean/port/select/secret`，带校验/默认值/范围/正则；渲染使用受限模板引擎（仅变量插值与有限控制结构，禁止任意代码/文件/环境访问），YAML 输出避免字符串注入（secret 通过 env/文件注入）。
- **无模板脚本**：v0.1 模板不执行任意宿主脚本；生命周期动作限于内置安全动作（部署、启动/停止/重启、卸载）；v0.1 模板动作仅支持 `restart` 等内置列表；高权限扩展需求走 WASM 插件，其他受控 hook 需新 ADR。
- **校验与安全约束**：Compose 结构化校验；v0.1 仅允许预构建镜像（不支持 `build` 上下文）；禁止危险宿主挂载（`/var/run/docker.sock`、`/`、`/etc` 等）与 privileged/cap_add（内置模板与 v0.1 用户导入 compose 同样拒绝，高级特性列入 v0.2+ 评估）；变量 schema 与端口/路径冲突预检；受管目录/路径安全由 Agent 校验。
- **应用源**：v0.1 仅支持随包内置只读模板（`/usr/share/rspanel/apps/`）。管理员添加外部 HTTPS 应用源、同步 Job、哈希/签名校验、`app_catalog_cache` 与 `/api/v1/app-store/sync` 属于 **v0.2** 规划（见 [roadmap.md](../roadmap.md) §3）。
- **生命周期**：安装/升级/卸载走异步 Job；卸载默认 `docker compose down` 保留数据卷/目录，删除数据需显式确认；失败保留日志并尽量回滚，不删除用户数据。

## 后果

### 正面

- 应用部署可复现、可审计，避免模板内恶意宿主脚本导致 root 失陷。
- 与容器模块共用 Compose 校验/运行机制；应用实例登记清晰，支持升级/卸载/状态检查。
- 与 WASM 插件职责分离：应用模板解决“部署软件”，插件解决“扩展面板功能”。

### 代价/风险

- 复杂应用若需要宿主机初始化/迁移脚本，v0.1 内置模板能力不足以自动完成，需要用户手动步骤或后续 hook/插件；模板生态吸引力受限。
- 自建受限模板引擎与变量校验、Compose 安全检查需要额外实现与测试。
- 外部应用源与签名信任体系在 v0.1 不提供（v0.2 规划）；v0.1 只信任随包内置模板。

### 缓解

- 优先内置高质量模板并文档化手动初始化步骤；后续通过 ADR 引入受限迁移动作或 WASM 插件扩展。
- 结构化解析 + 拒绝危险字段 + 受管目录限制 + 安装前预检；完善测试用例。
- v0.1 仅内置模板并校验清单哈希；v0.2 外部源强制 HTTPS/哈希/签名，管理员显式信任。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 某些传统面板允许模板执行任意 shell 安装/升级脚本 | 与 root Agent 最小权限目标冲突；审计与回滚困难 |
| 使用 Helm/Kubernetes 式模板 | 面向单机 Docker Compose 场景过重；依赖 K8s |
| 仅内置硬编码应用逻辑，无模板 | 扩展/维护成本高，无法让用户贡献应用 |
| 仅依赖 WASM 插件部署应用 | 插件运行在非特权 server 沙箱，无权操作 Docker/systemd；不适合作为部署引擎 |

## 验证

- 自动测试/检查：manifest schema/变量校验、模板注入/YAML 注入测试、危险挂载/privileged 拒绝测试、安装/升级/卸载回滚测试、受管目录路径安全测试。
- 手工/跨平台待验证项：在安装 Docker 的发行版环境完成内置模板安装/访问/卸载/数据保留验证。
