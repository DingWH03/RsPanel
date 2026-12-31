# 前端模块设计（web/）

> 实现状态（v0.1.0 未发布）：已实现 React+TS+Vite SPA、布局/路由守卫、登录/初始化、仪表盘、终端（xterm.js）、文件、服务进程、站点/证书入口、数据库、容器、应用商店预览、安全、任务、用户角色、审计、告警、插件、设置与个人页；中英/主题切换与 OpenAPI 生成物校验已启用。

## 1. 定位与技术栈

- 单页应用（SPA），由 `rspanel-server` 托管（构建产物内嵌或 `--web-root`）；与后端同源，API 前缀 `/api/v1`。前端从第一天具备主机上下文（`HostContext`，v0.1 固定 `local`；多机 M7+ 由顶部主机选择器切换）。
- 统一对话框：`ConfirmHost` + `confirmDialog`/`promptDialog`（Promise 式），焦点陷阱/Esc/遮罩关闭/焦点恢复、`aria-modal`、危险操作默认聚焦取消；所有页面禁止直接使用原生 `confirm`/`prompt`（统一弹窗无障碍与样式）。
- 技术选型（版本以 `web/package.json` + 锁文件为准）：React + TypeScript + Vite；React Router（数据路由）；TanStack Query（服务端状态/缓存/重试）；Zustand（本地 UI 状态）；react-hook-form + zod（表单与校验）；Tailwind CSS + 基于 Radix 的自有组件；ECharts（监控图表）；xterm.js（终端）；CodeMirror 6（文本/代码编辑）；i18next（i18n，zh-CN/en）；Vitest + Testing Library（单测）；Playwright（E2E，后续）。
- 包管理器：pnpm；Node LTS（版本在 `web/package.json` engines 与开发文档固定）。

## 2. 目录结构（规划）

```text
web/
├── src/
│   ├── app/                # main、router、providers、layout（Sidebar/Topbar）、theme、error boundary
│   ├── api/
│   │   ├── generated/      # 由 OpenAPI 生成的类型/客户端（禁止手改）
│   │   ├── client.ts       # fetch 封装：baseURL、cookie、CSRF 头、ProblemDetails 解析、request_id
│   │   └── queries/        # 按模块的 query key/查询 hooks（可选）
│   ├── features/           # 按业务模块组织：auth、dashboard、terminal、files、sites、databases、containers、apps、security、users、audit、alerts、settings、plugins
│   ├── components/
│   │   ├── ui/             # 按钮/表单/对话框/表格/标签页/Toast 等基础组件
│   │   └── charts/         # ECharts 封装
│   ├── stores/             # 本地 UI 状态（侧栏、主题、主机上下文/选择器、终端标签页等）
│   ├── lib/                # 工具：日期/字节格式化、权限判断、错误本地化、clipboard、下载
│   ├── locales/            # zh-CN/*.json、en/*.json
│   └── styles/             # Tailwind 入口与设计令牌
├── public/
├── tests/                  # 单测/组件测试/E2E（Playwright 后续）
└── scripts/generate-api.mjs
```

- 边界：`features/*` 不直接手写 `fetch`，统一通过 `api/client.ts` 与生成类型；跨 feature 复用放入 `components/ui` 或 `lib`；不在组件内复制后端业务规则（权限/校验以后端为准，前端仅镜像规则提示）。

## 3. 路由与布局

- 路由（示意）：`/setup`（首次初始化）、`/login`、受保护布局 `/`：
  - `/dashboard` 主机概览；`/hosts/:host_id/terminal`、`/files`、`/services`（主机级页面带 `host_id`，v0.1 为 `local`）
  - `/sites`、`/sites/:id`（站点与证书标签：站点配置 / 证书管理，路由 `/certificates` 指向该标签）；`/databases`、`/databases/:id`；`/containers`、`/containers/:id`；`/apps`、`/apps/:id`（应用商店与栈）
  - `/security`（防火墙/SSH/fail2ban/基线）
  - `/jobs`（任务中心：列表、详情、日志/取消/对账）；全局 Job 抽屉可从任意页面打开
  - `/logs`（日志中心，N1：面板日志/服务日志/站点日志/容器与 Stack 日志 Tab，归档下载与跟随；详见 [logging.md](logging.md)）
  - `/users`、`/roles`、`/audit`、`/alerts`、`/plugins`、`/settings`、`/profile`
- 布局：左侧导航（按权限过滤显示；任务中心/证书/主机分组全包含）+ 顶部栏（**主机选择器**：v0.1 仅显示 `local`，M7+ 列出可见主机与在线状态、最近使用/主机组筛选；Agent/Gateway 连接状态、活跃告警铃铛、当前用户/退出、语言/主题）+ 内容区。移动端/窄屏合并为抽屉导航。
- **主机上下文**：当前 `host_id` 存在 URL（主机级路径）或 Zustand + URL query/存储；切换主机刷新主机作用域查询（TanStack Query key 含 `host_id`）；资源创建表单自动带当前 `host_id` 并展示目标主机；离线/禁用主机禁用写操作并显示原因（`503 host_offline` + `host_id`）；v0.1 唯一值为 `local`。
- 路由守卫：未认证跳转 `/login`；未初始化跳转 `/setup`；无权限页面显示 403（不隐藏路由，但接口也会拒绝）；加载/错误/空状态统一组件。
- 忽略未授权隐藏的假象：按钮 disabled/hidden 仅体验优化，后端强制校验。

## 4. 状态管理与数据获取

- **服务端状态**：TanStack Query 管理缓存/失效/轮询；查询 key 统一（如 `['sites', 'list', params]`）；变更成功后 `invalidateQueries` 并展示 Toast；错误映射为 ProblemDetails 并本地化。
- **本地 UI 状态**：Zustand 存侧栏折叠、当前终端标签、当前主机上下文/选择器等；不存会话 token（Cookie 由浏览器管理）。
- **表单**：react-hook-form + zod schema（与后端 DTO 字段对齐但以后端校验为准）；字段错误按 `errors[].field` 映射；危险操作确认对话框要求输入名称或显式勾选。
- **实时**：
  - 全局 `EventSource('/api/v1/events?topics=...&host_id=...')` 或按页面订阅（统一 `useEventStream` 管理连接、重连、按 `type` 分发）；根据权限与当前主机/页面动态设置 topics/host_id（重新连接切换）；主题为 `host`（事件类型 `host.metrics` 等），不使用 `host:metrics`。
  - SSE 事件用于 invalidate Queries、更新 Job 进度/日志、主机实时指标、告警通知 Toast/铃铛、插件通知；宿主相关 payload 含 `host_id`，过滤/更新当前主机视图。
  - 终端使用 WebSocket（`xterm.js` + fit addon；二进制 Blob/ArrayBuffer；resize 发送 JSON 控制帧；断线提示并关闭标签）。
  - 轮询兜底：SSE 不可用/断线时关键页面（Job 详情、告警）退化为有限轮询（如 5s，页面隐藏暂停）。
- **错误边界**：路由级 ErrorBoundary；API `401` 统一跳登录（保留 `returnTo`）；`403`/`404`/`503` 页面级提示；显示 `request_id` 便于排障。

## 5. API 客户端

- 类型来源：`docs/api/openapi.json` → `web/scripts/generate-api.mjs` 生成 `src/api/generated/`（类型 + 轻量客户端或用 `openapi-fetch`）；生成物提交入库但 CI 校验重新生成无 diff。
- `client.ts` 封装：
  - 同源 `credentials: 'include'`；对非安全方法自动附加 `X-Rspanel-CSRF`（从内存/Auth store 获取，先 `GET /auth/csrf` 初始化）。
  - 统一解析 `application/problem+json` 为 `ApiProblem`；解析 `X-Request-Id`；支持 `Idempotency-Key`（表单提交重试时复用）。
  - 处理 `202` 返回 Job：提供 `useJob(jobId)` hook 订阅 SSE/轮询，展示进度与日志（虚拟滚动，仅保留最近 N 行 DOM）；Job 含 `host_id`/`operation_id`/`status`（含 `reconciling`，提供“对账/查看状态”入口 M7+）。
  - 下载/上传：`fetch` + Blob/流式上传（`XMLHttpRequest` 显示进度或 `fetch` 可读流）；不把大文件读入内存。
- 认证状态：`GET /api/v1/auth/me` 初始化当前用户/权限与主机范围；`usePermission('sites:manage')`/`useHostPermission(hostId, perm)` 判断（前端缓存，后端每次校验）；logout 清空所有 Query 缓存。
- 插件 UI：先 `POST /api/v1/plugins/{id}/ui-ticket` 获取短期 ticket → iframe `src=/plugin-ui/<id>/<version>/index.html?ticket=...`（sandbox="allow-scripts"，无 allow-same-origin）→ 父页面通过 `postMessage` 桥转发 `host_id`/RPC/事件并校验 `event.source === iframe.contentWindow`、pluginId、requestId；不依赖 `event.origin`。

## 6. 设计系统与 UI 准则（摘要，详见 [ui-guidelines.md](../ui-guidelines.md)）

- 视觉：现代运维控制台风格，信息密度中高但留白清晰；主色/语义色（success/warning/danger/info）令牌化；支持浅色/深色主题（跟随系统 + 手动切换），支持紧凑/舒适密度（可选）。
- 组件：基于 Radix 原语自建 Tailwind 组件（Button、Input、Select、Dialog、ConfirmDialog、Sheet、Tabs、Table、Badge、Toast、Tooltip、Dropdown、Skeleton、EmptyState、Pagination、CodeBlock、DiffViewer）；第三方组件按需引入，避免多套设计系统混用。
- 交互反馈：变更操作 → loading/禁用按钮 → Toast 成功/失败（错误含 code/request_id/可展开详情）；长任务显示 Job 进度条与日志抽屉；危险操作使用 ConfirmDialog（输入名称/勾选风险确认）；不可逆操作与数据删除用红色强调。
- 表格与列表：服务端分页/游标；列可排序/筛选（白名单）；空状态引导；批量操作（后续）；加载骨架而非全屏 spinner。
- 终端/日志：xterm.js 主题跟随明暗；日志尾部自动滚动可暂停、复制、下载；虚拟滚动；日志中心页面按 [logging.md](logging.md) 仅展示纯文本内容、限制行数/体积并支持固定路径日志归档下载。
- 图表：ECharts 体积按需引入；实时指标节流；颜色对色盲友好；无数据/断连状态清晰。

## 7. 国际化、可访问性与安全

- **i18n**：i18next，资源 `locales/zh-CN`（默认）与 `locales/en`；所有用户可见文案（导航、按钮、校验错误、Toast、空状态、帮助）均走 key；错误码映射 `errors.<code>`；日期/数字/字节格式化统一工具；插件 UI 语言通过桥传递。新增文案同时更新中英文（CI 可检查 key 对齐）。
- **可访问性**：语义化 HTML、表单 label 关联、键盘操作/焦点陷阱（Dialog）、焦点可见、颜色对比度 ≥ WCAG AA、图标按钮 `aria-label`、Toast `aria-live`、终端/图表提供替代文本或数据表。
- **安全**：
  - 不使用 `dangerouslySetInnerHTML` 渲染用户/日志/插件内容；Markdown 渲染（README/说明）必须净化（白名单标签/属性，禁止脚本/事件）。
  - 插件 iframe 使用 `sandbox="allow-scripts"` 无同源（opaque origin）；静态资源 `/plugin-ui/<id>/<version>/...` 通过短期 ticket 加载（无 Cookie 依赖）；桥接校验 `event.source === iframe.contentWindow`、插件 ID、请求 ID（不依赖 `event.origin`），不暴露 Cookie/父 DOM。
  - 不在 URL query 放敏感 token；不把密码/密钥写入 console/localStorage/sessionStorage；避免把 secret 回填到列表状态。
  - CSP 由服务端 HTML 响应设置（脚本同源、`frame-ancestors 'none'`、插件页面单独策略）。

## 8. 测试与性能

- 单测：工具函数（错误映射/权限/格式化）、关键组件（ConfirmDialog、表单校验、Job 进度、终端封装 mock）用 Vitest + Testing Library。
- 契约/类型：`tsc --noEmit`；OpenAPI 生成物与后端一致检查。
- E2E（Playwright，M4+ 逐步补齐）：初始化→登录→各模块黄金路径（创建站点/数据库/容器/应用/安全规则/用户/告警/插件）与权限拒绝场景。
- 性能：路由级代码分割；重组件（ECharts/xterm/CodeMirror）动态 import；列表虚拟化；SSE 更新节流/合并；构建产物体积分析（目标见 [performance.md](../performance.md)）。
- 验证门禁：`pnpm lint`、`pnpm typecheck`、`pnpm test`、`pnpm build`、生成物检查。

## 9. 验收要点（v0.1）

- 初始化、登录/TOTP、用户/角色/Token 管理页面可用且与后端权限一致；全局错误/加载/空状态完善；任务中心 `/jobs` 与证书页面/标签已定义并可用。
- 仪表盘实时指标/历史曲线；终端与文件核心操作；站点/数据库/容器/应用/安全/审计/告警/插件核心页面端到端可用；主机选择器与 `host_id` 上下文（v0.1 `local`）贯穿请求/SSE/Job。
- 插件 iframe UI ticket 与桥接校验测试通过。
- 中英文切换覆盖全部已实现页面；深色/浅色主题与键盘操作基本可用。
- 前端门禁（lint/typecheck/test/build）通过；无敏感信息落地本地存储或控制台。
