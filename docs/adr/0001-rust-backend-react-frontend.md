# ADR-0001: 后端采用 Rust（axum）与前端采用 React + TypeScript

- 状态：Accepted
- 日期：2026-12-29
- 相关文档/代码：[architecture.md](../architecture.md)、[modules/frontend.md](../modules/frontend.md)、[modules/server-api.md](../modules/server-api.md)

## 背景

rspanel 需要对标 1Panel 的服务器管理能力，同时强调安全、资源占用与可维护性。维护者已有 Rust 项目（uchat、rsTerminal、relayfetch）与 React/Vue 管理面板经验；用户确认前后端采用 **Rust + React + TypeScript**。需要明确后端框架、前端工程化与契约方式，避免实现期反复摇摆。

## 决策

- **后端**：Rust（edition 2024，stable）+ axum 作为 HTTP/WS 框架；sqlx 作为元数据库访问；utoipa 生成 OpenAPI；tokio 运行时；`tracing` 日志。
- **前端**：React + TypeScript + Vite 单页应用；React Router、TanStack Query、Zustand、react-hook-form + zod、Tailwind CSS + 基于 Radix 的自有组件；ECharts、xterm.js、CodeMirror 6 按需懒加载；pnpm 管理依赖。
- **契约**：浏览器 API `/api/v1` REST + OpenAPI 3.1；前端类型/客户端由 OpenAPI 导出生成，禁止手写重复契约；实时使用 SSE/WS（见 ADR-0004）。
- **构建**：前端构建产物默认内嵌进 `rspanel-server`（支持 `--web-root` 覆盖），由 server 同源托管，避免额外 Web 容器与跨域问题。

## 后果

### 正面

- 与维护者 Rust 技术栈一致，Agent/Server/领域模块共享类型与错误处理经验；内存安全与性能可控。
- React 生态成熟，便于实现复杂表格、图表、终端与管理界面；与用户已有管理面板经验契合。
- OpenAPI 生成链减少前后端契约漂移；单二进制部署简化安装。

### 代价/风险

- Rust 编译时间与前端依赖体积需控制；团队需同时维护两种生态。
- 自建组件库与设计系统需要投入；需严格避免多套 UI 库混用。
- 前端静态资源内嵌增加 server 二进制体积，可接受但需监控。

### 缓解

- Workspace 分层与增量编译；前端路由级分割与重组件懒加载；依赖审计（cargo deny/pnpm audit）。
- UI 规范与组件目录统一（[ui-guidelines.md](../ui-guidelines.md)）；CI 门禁与体积/性能基准。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| Rust + Vue 3（类似 1Panel 前端生态） | 用户明确选择 React + TS；React 组件生态与团队偏好匹配 |
| Rust + Flutter Web（复用 rsTerminal） | 管理后台表格/表单生态与 Web 开发效率较弱，首屏体积与可访问性成本高 |
| Go + Vue 3（1Panel 同栈） | 与现有 Rust 项目/工具链不一致，无法复用 Rust 领域经验 |

## 验证

- 自动测试/检查：前端 lint/typecheck/test/build 门禁；OpenAPI 导出与生成类型漂移检查；Rust workspace 质量门禁。
- 手工/跨平台待验证项：主流浏览器（Chromium/Firefox/Safari）界面兼容性；资源占用目标（[performance.md](../performance.md)）。
