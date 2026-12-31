# RsPanel 用户手册

> **文档状态：v0.1.0 已发布（2026-12-31）。** 本手册描述当前 v0.1.0 单机能力；多机与 v0.2+ 规划见 [roadmap.md](../../roadmap.md) 与 [multi-host.md](../../multi-host.md)。

RsPanel 是一个自托管的 Linux 服务器运维面板：在浏览器中完成主机监控、终端与文件管理、网站与反向代理、数据库、容器与应用商店、防火墙与安全、用户/权限/审计/告警等日常运维工作。v0.1 管理单台 Linux 主机（`local`）；远程多主机扩展设计见 [multi-host.md](../../multi-host.md)，将在 v0.2/v0.3 分阶段实现。

## 手册目录

| 主题 | 文档 |
|------|------|
| 安装、首次初始化、升级与卸载 | [install.md](install.md) |
| 首次登录、仪表盘与常见任务 | [getting-started.md](getting-started.md) |
| 设置、端口、反向代理与数据库后端 | [configuration.md](configuration.md) |
| 用户、角色、两步验证、API Token 与权限模型 | [permissions.md](permissions.md) |
| 常见问题、排障、恢复与已知限制 | [troubleshooting.md](troubleshooting.md) |

## 支持平台（v0.1 目标）

| 发行版系 | 安装包 | 包管理器 |
|----------|--------|----------|
| Debian / Ubuntu | `.deb` | apt |
| Fedora / RHEL 系 | `.rpm` | dnf |
| Arch Linux | `.pkg.tar.zst` | pacman |

- 架构：x86_64 与 arm64。
- 依赖 systemd；v0.1 不支持其他 init 系统。
- 多机（远程 Agent）计划在 v0.2/v0.3 提供；v0.1 仅管理本机（`local`）。
- 验证矩阵见 [install.md](install.md)；未测试平台会在发布说明中明确标注。

## 文档语言

- 简体中文：本手册（`docs/user-guide/zh-CN/`）。
- English：[docs/user-guide/README.md](../README.md)。

工程、架构与安全文档见 [docs/README.md](../README.md)；参与贡献见 [CONTRIBUTING.md](../../../CONTRIBUTING.md)。
