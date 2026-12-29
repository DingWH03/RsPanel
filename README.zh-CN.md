# rspanel

[English](README.md) | **简体中文**

rspanel 是一个面向 Linux 服务器的开源运维管理面板，目标是对标 1Panel 的核心能力：在浏览器中完成主机监控、终端与文件管理、网站与反向代理、数据库、容器与应用商店、防火墙与安全、用户/RBAC/审计/告警等日常运维工作。

> **当前状态：文档基线（v0.1.0，尚未开始业务实现）。**
> 本仓库当前只包含产品、架构、详细设计、模块设计、ADR、路线图与用户文档。实现将按 [docs/roadmap.md](docs/roadmap.md) 的里程碑推进，并在每轮验收后更新 [docs/features.md](docs/features.md) 与 [CHANGELOG.md](CHANGELOG.md)。

## 设计要点

- **前后端**：Rust（axum + sqlx + utoipa）+ React + TypeScript（Vite + TanStack Query + Tailwind CSS），前后端通过 REST/OpenAPI、WebSocket 与 SSE 交互。
- **双进程权限模型**：`rspanel-server` 以普通用户 `rspanel` 运行，负责 Web API、页面与元数据；`rspanel-agent` 以 root 运行，通过 Unix Domain Socket 执行受控的系统操作。权限校验、审计与业务编排在 server 侧完成。
- **存储**：默认使用内嵌 SQLite（WAL）；通过仓储抽象可切换 PostgreSQL / MySQL。密钥信封加密后落库。
- **发行与部署**：systemd 服务；打包支持 deb（Debian/Ubuntu）、rpm（Fedora/RHEL 系）、pacman（Arch）；支持 x86_64 与 arm64。
- **扩展机制**：内置模块 + 声明式应用商店模板 + WASM 组件模型插件系统（受控 host ABI、权限声明、资源限制与签名校验）。
- **文档驱动开发**：需求、架构、详细设计、模块边界、协议与 ADR 先行；功能、路线图与历史归档分离维护。
- **许可证**：MIT。

## 文档导航

完整索引见 [docs/README.md](docs/README.md)。英文首页见 [README.md](README.md)。

| 目标 | 入口 |
|------|------|
| 产品定位、范围与非目标 | [docs/product-requirements.md](docs/product-requirements.md) |
| 系统分层、进程拓扑与模块边界 | [docs/architecture.md](docs/architecture.md) |
| 关键流程、状态机与失败处理 | [docs/detailed-design.md](docs/detailed-design.md) |
| 各模块职责、接口与验收要点 | [docs/modules/README.md](docs/modules/README.md) |
| 内部/外部协议与事件约定 | [docs/protocols.md](docs/protocols.md) |
| 数据模型与迁移策略 | [docs/data-model.md](docs/data-model.md) |
| 威胁模型与安全约束 | [docs/security-model.md](docs/security-model.md) |
| 架构决策记录 | [docs/adr/README.md](docs/adr/README.md) |
| 计划与当前状态 | [docs/roadmap.md](docs/roadmap.md) / [docs/features.md](docs/features.md) |
| 开发与测试 | [docs/development.md](docs/development.md) / [docs/testing.md](docs/testing.md) |
| 用户手册 | [简体中文](docs/user-guide/zh-CN/README.md) / [English](docs/user-guide/README.md) |

## 快速开始（规划）

> 以下命令对应 v0.1 目标形态，实现完成前不可用。

```bash
# Debian / Ubuntu
sudo apt install ./rspanel_0.1.0_arm64.deb
# Fedora / RHEL 系
sudo dnf install ./rspanel-0.1.0-1.aarch64.rpm
# Arch Linux
sudo pacman -U rspanel-0.1.0-1-aarch64.pkg.tar.zst

# 初始化管理员（输出一次性 setup token）
sudo rspanel-ctl setup-token

# 启动服务
sudo systemctl enable --now rspanel-agent rspanel-server
```

随后访问 `http://127.0.0.1:7080`（默认只监听本机，推荐经反向代理启用 HTTPS），使用 setup token 完成管理员初始化。详见 [安装指南](docs/user-guide/zh-CN/install.md) 与 [部署文档](docs/deployment.md)。

## 仓库结构（规划）

```text
rspanel/
├── crates/                 # Rust workspace（server / agent / 领域模块 / 存储 / 协议 / 插件）
├── web/                    # React + TypeScript 前端
├── docs/                   # 工程文档、ADR、API、模块设计与用户手册
├── packaging/              # deb / rpm / pacman、systemd unit、sysusers/tmpfiles
├── scripts/                # 校验与开发辅助脚本
├── Cargo.toml / Cargo.lock
├── VERSION
├── CHANGELOG.md
├── CONTRIBUTING.md
├── SECURITY.md
└── LICENSE
```

当前仅创建 `docs/` 与项目治理文件；代码目录随 M1 里程碑建立。

## 贡献

请阅读 [CONTRIBUTING.md](CONTRIBUTING.md) 与 [docs/development.md](docs/development.md)。文档同样是代码的一部分：协议、数据模型、权限、安全默认值或用户可见行为变化时，必须在同一轮变更中同步文档与 ADR。

## 许可证

[MIT](LICENSE) © 2026 DingWH03
