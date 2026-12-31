# ADR-0014: 应用商店采用独立 Git 仓库作为官方与用户自定义应用源

- 状态：Accepted（2026-12-30 用户确认；官方仓库与签名密钥仓库已落地，应用商店同步/安装实现按 ISSUE-045 / ISSUE-013 推进）
- 日期：2026-12-30
- 相关文档/代码：[app-store-repository.md](../app-store-repository.md)、[modules/containers-apps.md](../modules/containers-apps.md)、[ADR-0007](0007-app-store-declarative-templates.md)、[data-model.md](../data-model.md)、[security-model.md](../security-model.md)、[roadmap.md](../roadmap.md)

## 背景

ADR-0007 已确定应用是受管 Compose stack、模板是只包含声明式 manifest/Compose 模板/变量 schema 的数据，禁止脚本与任意宿主操作；但当时应用源规划为 v0.1 仅随包内置只读模板、外部源留给 v0.2。

维护者要求：

- 应用模板与官方应用商店**独立成仓**，仓库本身既是模板参考实现也是官方商店；
- 用户可以使用**自己的代码仓链接**作为应用商店（fork/企业内部仓库/第三方社区仓库），由 RsPanel 管理多个源；
- 引入外部仓库后仍必须保证不执行不可信代码、可复现安装、签名/哈希校验、失败保留旧缓存与清晰信任提示。

## 决策

- **独立官方仓库**：新增 `rspanel-appstore` 仓库（建议路径/远端 `DingWH03/rspanel-appstore`）承载官方模板、schema、校验/索引脚本与签名流程；RsPanel 主仓库不硬编码应用模板，只实现仓库格式消费、同步缓存、签名验证、目录 UI 与安装编排。
- **通用仓库格式 v1**：根目录 `rspanel-store.yaml` + `index.json` + 可选 `rspanel-store.sig` + `templates/<app_id>/<version>/{manifest.yaml,compose.yaml.tmpl,README.md,icon.*}`；manifest/Compose 限制沿用 ADR-0007（预构建镜像、安全挂载、变量 schema、无脚本/hook、受限 `{{ var }}` 占位符、secret 通过 `.env` 0600 注入）。
- **多源模型**：server 维护 `app_sources`、`app_source_snapshots`、`app_catalog_cache`；支持内置官方源（固定 Ed25519 指纹）与管理员添加的自定义 Git HTTPS URL + 可选 ref；自定义源信任模式为 `pinned_key`（固定指纹）、`tofu`（首次同步后待管理员确认指纹）或 `allow_unsigned`（显式警告，仍校验哈希）。
- **同步与缓存**：`POST /app-store/sources/{id}/sync` 触发 `app-store.sync` Job；受限 Git 拉取（HTTPS-only、禁 hooks/系统配置/submodule、超时/大小限制）→ 固定 commit SHA → 校验 store/index/signature/文件哈希/全部 manifest 与 Compose 安全 → 原子写入不可变快照并切换 active；失败保留旧快照。安装/升级固定引用快照与哈希，不直接使用移动分支内容。
- **API 与权限**：`/api/v1/app-store/sources*`、`/catalog`、`/install` 等统一使用 `apps:read`/`apps:manage`；源同步/信任/安装/升级审计；凭据引用 `secrets` 表且不回显；敏感变量不写入 Job params/日志。
- **共享实现边界**：计划新增共享 crate `rspanel-appstore` 负责仓库格式解析、校验/哈希/验签与安全渲染；server 负责同步/API/缓存，Agent 负责最终 Compose 渲染校验与受管目录 apply（保持非特权/root 边界）。

## 后果

### 正面

- 应用生态与主程序解耦，模板可独立版本化、贡献、审计和发布；官方仓库同时充当格式示例与用户 fork 模板。
- 用户能使用自有/内部仓库作为应用商店，同时保持数据只读、可复现与最小权限边界。
- 签名、TOFU 待确认、哈希链与不可变快照避免远程仓库变更直接影响已安装实例。
- 继续复用 Compose stack 受管目录、Job 取消/日志、审计与权限模型，不引入模板脚本执行面。

### 代价/风险

- 新增同步 Job、Git 拉取、签名信任、缓存快照与源管理 UI，工作量增加（列入 ISSUE-045 与 ISSUE-013/N3-4）。
- 用户自定义仓库若允许未签名模式，仍有供应链风险；需要通过显式警告、审计与默认 TOFU 降低。
- Git 依赖/出站网络、私有仓库凭据管理、仓库大小限制与 SSRF 防护需要专门测试和文档。
- 官方仓库签名密钥的保管/轮换与 CI 发布流程需要维护者运维。

### 缓解

- 默认官方源固定指纹；自定义源默认 `tofu`，首次同步需管理员核对指纹后激活；未签名需显式选择并始终显示警告。
- 同步强制 HTTPS/禁危险 Git 协议与 hooks、严格路径/大小/文件数限制、失败保留旧快照；模板渲染后再经过 Compose 安全策略复检。
- 私有仓库凭据仅存 `secrets` 表加密引用，通过临时 askpass/环境传递，日志/Job 参数/审计脱敏。
- 先用独立官方仓库+校验脚本固化协议，再实现 `rspanel-appstore` crate 与 server/Agent 集成；提供完整 UT/IT（含恶意仓库用例）。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 模板随 RsPanel 主包内置，外部源继续留到 v0.2 | 不满足维护者“官方商店独立仓库、用户仓库作为商店”的要求，模板迭代与主程序发布耦合 |
| 由 RsPanel 提供中心化 SaaS 应用商店 API | 需要托管服务与信任集中，离线/自建/私有仓库不可用；与开源面板定位不符 |
| 直接用户提供任意 HTTP 索引 JSON（无 Git） | 缺少版本历史/提交固定/仓库协作与 CI；可后续在 v2 作为简单静态源扩展，v1 统一 Git 仓库 |
| 允许仓库模板执行安装脚本/hook | 违反 ADR-0007 与 root Agent 最小权限边界，审计/回滚困难 |
| 只信任仓库内自带公钥 | 攻击者可同时替换仓库与公钥，无法建立信任根；必须使用客户端内置或管理员固定指纹 |

## 验证

- 自动测试/检查：仓库校验/索引确定性、签名验证（正确/错误/篡改/密钥轮换）、同步 Job（成功/失败保留旧快照/TOFU 待信任/未签名警告/SSRF 与大小限制）、manifest/变量/模板注入与 Compose 危险字段拒绝、安装/升级/卸载与 secret 不落日志测试。
- 手工/跨平台待验证项：创建独立 `rspanel-appstore` 仓库并运行校验 CI；在装有 Docker 的发行版从官方源与一个自定义 fork/私有源同步并安装、升级、卸载验证；确认离线/同步失败时旧缓存可用。
