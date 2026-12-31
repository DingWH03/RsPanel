# 终端与文件模块（terminal-files）

> 实现状态（v0.1.0 未发布）：已实现 PTY+UDS 帧+WS 桥接与终端页面、终端 shell/cwd 白名单与环境清理、并发上限、双端空闲/最大时长超时、WS Origin 校验、64KiB 帧上限、容器 exec 终端（`terminal.open` 带 `container_id`，仅 `docker exec -it <id> sh|bash`，复用同一 WS/会话/超时链路）；文件路径规范化/受保护路径/读写/ETag/原子写、Agent 会话分块流式上传、Range/ETag 流式下载、归档/解压 API 与页面；openat2 路径沙箱强化已完成（`RESOLVE_IN_ROOT|RESOLVE_NO_MAGICLINKS` + 父目录 fd 相对 `O_NOFOLLOW` 操作，旧内核回退；UT 覆盖符号链接逃逸/删除/解压安全）；剩余跨发行版 E2E 收尾。

## 1. 职责与边界

- **Web 终端**：通过 Agent 在宿主创建 PTY 会话，浏览器使用 WebSocket 双向传输原始字节；支持窗口调整、多会话、超时断开与审计；支持容器 exec 会话（`POST /api/v1/containers/{id}/exec`，经 `terminal.open` 传 `container_id` 由 `rspanel-terminal` 启动 `docker exec -it <id> sh|bash` PTY，`cwd` 被拒绝，shell 白名单仅 `sh`/`bash`/`/bin/sh`/`/bin/bash`，要求 `containers:manage` + `terminal:use` 并审计 `containers.exec`）。
- **文件管理**：安全路径解析下的浏览、上传、下载、文本编辑、创建、重命名、复制、移动、删除、权限修改、压缩/解压；支持大文件流式处理与大目录分页。
- 实现位置：`rspanel-terminal`、`rspanel-fs`（Agent 领域 crate，供 Agent 调用）；server 仅负责 API、Job/主机范围权限/审计与流式转发（本地经 UDS WS/文件流；M7+ 远程经 Gateway `STREAM_*` 帧，浏览器无感）。
- **主机绑定**：终端/文件操作均以 `host_id` 为目标（v0.1 为 `local`）；终端会话在创建时绑定 `host_id` 与用户，文件 API 请求携带 `host_id`，服务端按 `AgentRegistry` 路由到对应 Agent；不支持在会话中途切换主机。
- **不负责**：远程 SSH/SFTP（不在 v0.1 范围；未来可作为独立模块）、编辑器高级语言服务（v0.1 仅纯文本编辑，前端使用 CodeMirror）。

## 2. Web 终端设计

### 2.1 会话生命周期

1. 用户 `POST /api/v1/terminal/sessions`（`{host_id, cols, rows, shell?, cwd?}`）→ server 校验 `terminal:use` 与目标主机范围、并发上限、`cwd` 合法（默认 `/root` 或 `/`，受路径安全约束）→ 生成 session 记录（内存/短 TTL，关联用户与 `host_id`）。
2. Server 调 Agent `terminal.open`（`{cols, rows, shell, cwd}`）→ Agent 选择 shell（配置默认/用户默认登录 shell，校验绝对路径存在且在白名单如 `/bin/bash`,`/bin/sh`,`/bin/zsh`,`/usr/bin/fish` 或明确配置），以 root 身份 `forkpty`，设置受控环境（`TERM=xterm-256color`、`HOME=/root`、`USER=root`、`SHELL`、`PATH` 安全值、`LANG`），工作目录校验。
3. 返回 `{session_id, host_id, ws_url}`；浏览器连接 `/api/v1/ws/terminal/{session_id}`，server 校验会话归属/Cookie/Origin 后桥接目标 Agent（本地 `/ws/v1/terminal/{stream_id}`；远程 Gateway `STREAM_*` 帧）。
4. 帧：二进制 PTY 字节透传；文本控制 `resize`（调用 `TIOCSWINSZ` 并发送 `SIGWINCH`）、`ping/pong`、`exit`、`error`。
5. 结束：用户关闭/断开、shell 退出、空闲超时（默认 30 分钟）、最大时长（8 小时）、管理员/权限变更强制断开。Agent 关闭 PTY master，向进程组发 `SIGHUP`，宽限期后 `SIGKILL`，回收子进程避免僵尸。
6. 审计：创建与结束事件（用户、`host_id`、session_id、来源 IP、shell、尺寸、时长、结束原因），不记录按键/输出内容。

### 2.2 缓冲区与背压

- Agent 每会话输出环形缓冲 ≤ 256 KiB（用于短时断线/重连回放评估；v0.1 断开即结束会话，不提供 reattach）。
- 输出转发使用有界 channel；浏览器读得慢时暂停读取 PTY（背压），避免内存增长；输入帧限速与单帧上限 64 KiB。
- 终端会话记录存内存（server 与 agent 各自），重启即失效并清理（Agent 启动时清理遗留子进程）。

### 2.3 安全

- 权限 `terminal:use`；只允许管理员/操作员角色（Viewer 默认无权限）。
- 会话绑定用户与来源会话；WebSocket 必须携带同源 Cookie 与通过 `Origin` 校验；不支持 URL 中的长期 token。
- Agent 不解释输入内容，不提供“执行命令并返回输出”的非会话 RPC（避免绕过终端审计/交互模型）。
- Shell 选择白名单与路径校验；环境变量清理避免注入（如 `LD_PRELOAD`、`BASH_ENV` 等不继承外来值）。
- 二次验证/高危提示：如需可配置“打开 root 终端需输入密码确认”（v0.1 可作为设置项或后续增强，文档列出候选）。

## 3. 文件管理设计

### 3.1 路径安全模型（`rspanel-fs`）

- 所有操作使用规范化的绝对路径字符串作为输入，但实际打开通过能力句柄逐级进行：
  1. 解析路径：拒绝空字节、控制字符（除合法 UTF-8 文件名外按规则）、过长路径（> 4096）；规范性检查（`..` 必须在规范化中消解，不允许穿越到根之上）；
  2. 以根（`/`）打开目录句柄，逐段 `openat` + `O_NOFOLLOW`（或 Linux `openat2` `RESOLVE_BENEATH|RESOLVE_NO_MAGICLINKS` 可用时优先），遇到符号链接时按操作语义处理：
     - 列表/stat 可展示链接信息但不跟随越界（lstat 优先）；
     - 读写/删除等操作默认不跟随最终符号链接；父目录中的符号链接解析结果必须仍在允许根内（`rspanel-fs` capabilities 模型保证）；
  3. 禁止通过路径穿越访问 `/proc/self/fd` 等魔法链接。
- 受保护路径策略（可配置）：v0.1 默认作为 root 文件管理器可访问宿主文件，但对危险目录操作给出提示/限制（如直接修改 `/etc/passwd` 允许但审计；`/proc`、`/sys` 等只读/禁止写；不提供直接写块设备）。配置 `files.protected_paths` 支持额外保护路径（拒绝写/删除）。
- 所有路径字符串进入审计前截断到合理长度；不将文件内容写入日志。

### 3.2 操作语义

| 操作 | 语义与约束 |
|------|------------|
| 列表 | 分页/截断（默认 ≤ 2000 项，返回 `truncated` 标志）；字段：name、kind（file/dir/symlink/other）、size、mode（含符号权限）、mtime、owner/group（uid/gid + 可解析名称）、symlink_target（可选）；隐藏文件可选包含；排序白名单（name/size/mtime/kind，asc/desc） |
| stat | 单文件元数据 + 可选哈希（sha256 仅对小文件或显式请求，带大小上限） |
| 读取 | `files.read` 支持 `offset`/`length`（≤ 8 MiB/次，流式大文件用下载）；文本预览另行限制 ≤ 2 MiB 且 UTF-8 检测 |
| 写入/编辑 | `files.write`（原子写）：同目录临时文件（0600）→ 写入 → fsync → 保留原权限/属主（新建默认 0644，可配置 umask）→ rename；支持 `expected_etag`（mtime+size 或哈希）乐观锁，冲突返回 `409 file_changed`；禁止写目录/设备（仅普通文件或新建） |
| 创建目录 | `mkdir`（可递归 `parents`，受路径安全约束） |
| 重命名/移动 | `rename`（同文件系统原子；跨设备返回明确错误，移动由后续版本或 copy+delete 明确语义实现，v0.1 移动限同设备） |
| 复制 | 小文件直接复制保留权限；目录递归复制需限制条目/大小并走 Job（大复制）或同步上限；`overwrite` 显式参数 |
| 删除 | 文件/空目录直接删除；非空目录需 `recursive:true` 且二次确认（`confirm_name`）；不跟随符号链接删除目标（删除链接本身） |
| 权限修改 | `chmod`（mode 八进制/符号解析后校验），`chown`（uid/gid 数值或名称解析）；写审计 |
| 上传 | 流式 PUT 到临时文件 → 校验大小/配额 → 原子替换；临时文件失败/取消清理；文件名非法拒绝；支持覆盖确认 |
| 下载 | 流式 GET 支持 Range/ETag；符号链接默认拒绝/按解析结果（不跟随越界） |
| 压缩 | `tar.gz`/`zip` 等受支持格式打包选定路径到目标归档（临时文件 + 原子 rename）；限制条目数与总大小 |
| 解压 | 校验归档格式与条目：拒绝绝对路径、`..` 穿越、设备文件、超出目标目录的链接；限制条目数/解压总大小/压缩比；默认移除 setuid/setgid 位；目标冲突策略（拒绝/覆盖需显式参数） |

### 3.3 大文件与性能

- 读写在阻塞线程池（`spawn_blocking`）执行，分块 64–256 KiB；不在异步线程做同步磁盘 IO。
- 上传/下载流式转发（server ↔ agent ↔ browser）不整文件入内存；限并发与总带宽可选。
- 目录列表/复制/归档/解压对大目录设置条目/时间上限，超出转为 Job（如大目录递归复制/压缩/解压建议 Job，v0.1 可先限制大小同步执行，M2 细化）。

## 4. Agent RPC 与流接口

| 接口/方法 | 说明 |
|-----------|------|
| `terminal.open` / `terminal.close` | 创建/关闭 PTY 会话；返回 `stream_id`；WS `/ws/v1/terminal/{stream_id}` 传输数据 |
| `files.stat` | 元数据（+ 可选哈希） |
| `files.list` | 目录列表（分页/排序/截断标志） |
| `files.read` | 读取范围（≤ 8 MiB） |
| `files.write` | 写入（小文件同步；大文件走流式 PUT） |
| `files.mkdir` / `files.rename` / `files.remove` / `files.copy` / `files.chmod` / `files.chown` | 对应文件操作 |
| `files.archive` / `files.extract` | 归档压缩/解压（参数：格式、路径、目标、限制） |
| `GET/PUT /files/v1/content` | 流式下载/上传（见 [protocols.md](../protocols.md) §4.6） |

## 5. 浏览器 API

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `POST /api/v1/terminal/sessions` | `terminal:use` | 创建终端会话（返回 ws_url/session_id） |
| `DELETE /api/v1/terminal/sessions/{id}` | `terminal:use`（本人会话） | 关闭会话 |
| `GET /api/v1/ws/terminal/{id}` | `terminal:use` | WebSocket 终端连接 |
| `GET /api/v1/files/list?host_id=&path=&cursor=&limit=&sort=` | `files:read` | 列目录（`host_id` v0.1 为 `local`） |
| `GET /api/v1/files/stat?host_id=&path=` | `files:read` | 元数据 |
| `GET /api/v1/files/read?host_id=&path=&offset=&length=` | `files:read` | 读取/文本预览 |
| `PUT /api/v1/files/content?host_id=&path=&mode=&expected_etag=` | `files:write` | 流式上传/写入 |
| `GET /api/v1/files/content?host_id=&path=&download=1` | `files:read` | 流式下载（支持 Range） |
| `POST /api/v1/files/mkdir` / `move` / `copy` / `remove` / `chmod` | `files:write` | 变更操作（`remove` 目录需 `recursive`+确认字段；大操作返回 Job 202） |
| `POST /api/v1/files/archive` / `extract` | `files:write` | 压缩/解压（大操作 Job 202） |

- 事件：文件类操作完成后可发 `resources` 或专用 `files` 事件（v0.1 前端操作后刷新即可；任务型操作走 `job` 事件）。

## 6. 权限与审计

- 权限与主机范围：`terminal:use`；`files:read`（列表/读取/下载/stat）；`files:write`（写入/上传/删除/重命名/复制/移动/权限/归档）；均需对目标 `host_id` 有权限（v0.1 全局/`local`）。
- 审计动作：`terminal.open`、`terminal.close`（含时长）；`files.write`、`files.upload`、`files.download`（敏感/显式）、`files.delete`、`files.rename`、`files.copy`、`files.chmod`、`files.archive`、`files.extract`；记录路径、结果、大小摘要（截断），不记录内容/按键。

## 7. 异常与边界

- 权限不足/只读文件系统/磁盘满/文件名过长/不存在/已存在：返回对应稳定错误码（`permission_denied`、`insufficient_storage`、`invalid_argument`、`not_found`、`already_exists`）。
- 符号链接/硬链接攻击、`/proc` 魔法路径：拒绝并审计拒绝事件（可选）。
- 上传中断/取消：服务端与 Agent 清理临时文件；不残留部分目标文件。
- 终端子进程异常退出/挂死：会话关闭流程回收，前端显示退出码/原因。
- 大目录/大文件超限：明确提示限制值，引导使用分页/流式/Job。

## 8. v0.1 验收要点

- 路径穿越、符号链接逃逸、归档解压攻击（zip slip / zip bomb / 设备文件）安全测试全部通过。
- 终端：创建→WS 收发→resize→关闭全链路在 Debian/Ubuntu、Fedora、Arch（环境允许）验证；超时/多会话上限/异常断开清理测试。
- 文件：上传/下载（含大文件流式内存平稳）、原子写/冲突检测、权限保留、递归删除确认、压缩解压测试。
- 权限与审计：Viewer/无权用户访问终端、上传、删除被拒；审计事件含 actor/路径/结果/request_id。
