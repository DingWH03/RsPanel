# ADR-0004: 对外 REST + OpenAPI，实时使用 WS/SSE

- 状态：Accepted
- 日期：2026-12-29
- 相关文档/代码：[api/README.md](../api/README.md)、[protocols.md](../protocols.md)、[modules/server-api.md](../modules/server-api.md)

## 背景

rspanel 需要同时服务浏览器 SPA、自动化客户端（CI/脚本）与第三方集成，并支持终端双向字节流、Job 进度/日志、实时监控指标与告警推送。用户确认采用 **REST + OpenAPI + WS/SSE**。需要统一错误模型、异步任务语义、事件格式与版本策略，避免各模块各自发明接口风格。

## 决策

- **REST**：统一前缀 `/api/v1`，JSON 请求/响应，资源化路径与显式权限；输入/输出 DTO 定义于 `rspanel-proto` 并标注 `utoipa::ToSchema`；OpenAPI 导出物 `docs/api/openapi.json` 由 `rspanel-ctl export-openapi` 生成，前端 TypeScript 类型/客户端由生成脚本产出，禁止手改。
- **错误模型**：RFC 9457 Problem Details（`application/problem+json`），包含稳定 `code`、`request_id` 与字段级 `errors[]`；不泄露内部路径/SQL/密钥。
- **认证**：浏览器使用 HttpOnly/SameSite Cookie 会话 + `X-Rspanel-CSRF`；自动化使用 `Authorization: Bearer rsp_<id>_<secret>` API Token（无需 CSRF）；详见 ADR-0010。
- **异步**：耗时/外部副作用操作返回 `202 Accepted` + Job 资源（`Location: /api/v1/jobs/{id}`）；统一 Job 端点与 SSE 进度/日志；支持 `Idempotency-Key`。
- **SSE**：`GET /api/v1/events?topics=...` 用于 Server→浏览器通知（Job、主机指标、告警、资源状态、插件通知）；事件信封 `{topic,type,ts,payload}`；按权限过滤主题与资源；支持心跳、`Last-Event-ID` 短时重放、慢消费者背压。
- **WebSocket**：仅用于终端等双向字节流（`/api/v1/ws/terminal/{id}`），二进制帧为 PTY 原始字节，文本 JSON 为控制消息；握手校验 Cookie/Origin/会话归属。
- **版本化**：`/api/v1` 内向后兼容增量；破坏性变更走新版本路径并保留弃用期；Agent 协议与插件 ABI 独立版本化。

## 后果

### 正面

- REST/OpenAPI 便于生成文档、客户端、SDK 与自动化；问题详情和稳定 `code` 让错误处理与本地化一致。
- SSE 使用纯 HTTP，事件推送简单、易于通过反向代理与浏览器 EventSource；WS 专用于终端的全双工低延迟场景。
- 异步 Job + SSE 让长任务体验一致，不让 HTTP 请求长时间挂起。

### 代价/风险

- SSE 跨代理需禁用缓冲并配置超时（部署文档提供示例）；浏览器同源连接数限制需按标签页合并连接。
- 事件不保证持久投递；客户端断线依赖 `Last-Event-ID` 短时重放 + REST 查询兜底，需要前端状态同步设计。
- OpenAPI 生成链增加构建步骤；必须靠 CI 漂移检查防止文档/代码不一致。

### 缓解

- 统一 SSE 网关（有界队列、心跳、权限过滤、溢出处理）；关键状态以数据库为准，前端断线后 invalidate/重新查询。
- 契约测试与 CI 生成漂移检查；文档明确各模块事件 `type` 与端点权限。
- 反向代理配置（`proxy_buffering off`、长 read timeout、WebSocket upgrade）写入 [deployment.md](../deployment.md)。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 全 JSON-RPC（类似 rsTerminal Web） | 对外集成与 OpenAPI 生态弱于 REST；管理面板 CRUD 资源化更自然 |
| GraphQL + Subscription | 查询灵活但对文件/终端/长任务与权限过滤复杂度高；调试与缓存成本大 |
| 全程 WebSocket | 自动化/调试/代理兼容性差；REST + 少量 WS/SSE 更简单可靠 |
| 仅轮询无 SSE | 实时体验差、监控/Job 日志开销高 |

## 验证

- 自动测试/检查：OpenAPI 导出漂移检查；Problem Details/错误码测试；SSE 主题权限过滤/心跳/重放/慢消费者测试；WS 认证/Origin 测试；Job 202/幂等测试。
- 手工/跨平台待验证项：Caddy/Nginx 反代下 SSE/WS 行为；主流浏览器 EventSource/WS 兼容性。
