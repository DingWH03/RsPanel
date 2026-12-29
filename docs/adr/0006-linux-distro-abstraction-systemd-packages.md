# ADR-0006: Linux 发行版适配：systemd + apt/dnf/pacman

- 状态：Accepted
- 日期：2026-12-29
- 相关文档/代码：[product-requirements.md](../product-requirements.md)、[modules/privileged-agent.md](../modules/privileged-agent.md)、[release-process.md](../release-process.md)

## 背景

RsPanel 运行在多种 Linux 服务器环境：Debian/Ubuntu（deb/apt）、Fedora/RHEL 系（rpm/dnf）、Arch Linux（pacman），以及 x86_64 与 arm64（如 Armbian 设备）。面板需要安装/管理 Nginx/OpenResty、数据库、Docker、fail2ban 等软件，并操作 systemd 服务；不同发行版的包名、服务单元、配置目录与初始化工具存在差异。用户明确支持 **deb / rpm / pacman**。

## 决策

- **基线要求**：依赖 `systemd` 作为服务管理；v0.1 支持 Debian/Ubuntu、Fedora/RHEL 系、Arch Linux；CPU 架构 x86_64 与 arm64；非 systemd 环境不在 v0.1 支持范围。
- **包管理适配层 `rspanel-pkg`**：定义 `PackageManager` trait（查询/安装/卸载/更新/已安装版本/仓库可用性），实现 `Apt`、`Dnf`、`Pacman`；Agent 启动时探测 `/etc/os-release` 与可用命令，注册能力 `/health/v1` 的 `pkg.manager`。所有包安装/查询只能经该适配层，命令参数数组、非交互环境（`DEBIAN_FRONTEND=noninteractive` 等）。
- **能力探测优先**：服务名、配置目录、Web 服务器后端（OpenResty/Nginx）、数据库初始化工具、防火墙后端（UFW/firewalld）、Docker 包名等均通过探测确定，不假设固定路径；探测失败返回 `dependency_missing`/`not_supported` 并给引导。
- **发行版差异封装**：在领域模块内按适配器/策略实现（例如 PostgreSQL 在 Debian 使用 `pg_createcluster`/`pg_lsclusters`，RHEL 系使用 `postgresql-setup --initdb`；Ubuntu 有 UFW，Fedora 有 firewalld；sshd Include 目录探测）。新增发行版支持通过适配器扩展，不污染通用流程。
- **RsPanel 自身分发**：打包 deb（Debian/Ubuntu）、rpm（Fedora/RHEL 系）、pacman（Arch）；统一安装布局（`/usr/bin`、`/etc/rspanel`、`/var/lib/rspanel`、`/run/rspanel`、systemd units、sysusers/tmpfiles），由各格式打包脚本适配。
- **测试矩阵**：Debian/Ubuntu、Fedora 系/RHEL 代表、Arch 的 systemd 环境（容器/VM）执行安装与模块黄金路径；x86_64/arm64 至少覆盖其一完整矩阵，另一架构基本安装/冒烟验证并如实记录未覆盖项。
- **多机分发（ADR-0013）**：M7+ 提供 Agent-only 安装包（deb/rpm/pacman，仅 `rspanel-agent` + systemd unit/注册配置），支持远程主机注册/证书轮换/滚动升级（排空→签名包安装→健康检查→失败回滚）；Agent 不监听入站端口。

## 后果

### 正面

- 覆盖主流自托管 Linux 发行版与 ARM 设备；探测驱动使适配差异可逐步扩展而非硬编码。
- 包安装/服务操作集中于适配层，便于权限、超时、输出上限与安全校验统一实现。
- 统一包布局与打包脚本降低安装/升级/卸载认知成本。

### 代价/风险

- 三发行版 × 多模块的兼容测试成本高；部分发行版包名/工具缺失（如 OpenResty 不在默认仓库、RHEL 系需额外仓库）会导致功能不可用。
- 容器环境缺少 systemd/特权，集成测试需要特权容器或 VM，CI 资源成本高。
- 发行版升级可能改变配置目录/工具行为，适配层需维护。

### 缓解

- 能力探测 + 明确错误引导 + 文档列出本版本验证/未验证矩阵；不承诺未验证行为。
- 测试优先覆盖关键路径与差异点；未覆盖平台在发布说明标注。
- 模块接口与包管理器解耦；无法自动安装时提供手动步骤/提示，不静默失败。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 仅支持 Debian/Ubuntu | 不满足用户对 rpm/pacman 的要求与 Arch/ARM 生态 |
| 全部静态打包 / 自带运行时（不依赖系统包管理器） | 与系统集成差、磁盘/安全更新复杂；数据库/Docker 等仍需系统服务 |
| 要求容器化运行面板并管理宿主 | 宿主 systemd/网络/SSH 管理受限；不贴合 1Panel 单机形态 |
| 仅依赖配置探测不做适配抽象 | 差异散落各模块，维护与测试困难 |

## 验证

- 自动测试/检查：`rspanel-pkg` 的 fake 命令输出单测（解析 apt/dnf/pacman 输出）；各模块适配器单元测试；分发版容器冒烟（安装包、服务启动、能力探测）。
- 手工/跨平台待验证项：在 Debian/Ubuntu、Fedora、Arch 的 systemd 环境（x86_64 与 arm64 可用时）完成安装/模块黄金路径并记录证据。
