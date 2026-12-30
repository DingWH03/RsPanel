# 安装、首次初始化与卸载

> 状态：v0.1.0 实现基线（未发布）。M1–M5 核心垂直切片已实现并在 Debian 12 arm64 本地验证；文中标注为规划或后续的能力（TOTP、API Token、ACME、数据库纳管、Compose Stack、告警发送、WASM 插件、多机）当前尚未启用，详见 [roadmap.md](../../roadmap.md)。

## 1. 环境要求

- 支持 systemd 的 Linux：Debian/Ubuntu、Fedora/RHEL 系、Arch Linux。
- CPU 架构：x86_64 或 arm64。
- 安装软件包与执行 `rspanel-ctl` 需要 root（或 sudo）。
- 推荐准备域名与反向代理（Caddy/Nginx）通过 HTTPS 访问面板。
- 面板默认只监听 `127.0.0.1:7080`，不要直接把该端口暴露到公网。

## 2. 安装

> RsPanel 使用独立系统用户/组 `rspanel`（无登录 shell）运行非特权 `rspanel-server`；`rspanel-agent` 以 root 运行，仅通过 `/run/rspanel/agent.sock`（`0660 root:rspanel`）与本机 server 通信。

从发布页下载对应发行版与架构的安装包，如提供校验和请先核对，然后安装：

```bash
# Debian / Ubuntu（示例：arm64）
sudo apt install ./rspanel_0.1.0_arm64.deb

# Fedora / RHEL 系（示例：aarch64）
sudo dnf install ./rspanel-0.1.0-1.aarch64.rpm

# Arch Linux（示例：aarch64）
sudo pacman -U rspanel-0.1.0-1-aarch64.pkg.tar.zst
```

安装内容：

- `/usr/bin/rspanel-server`、`/usr/bin/rspanel-agent`、`/usr/bin/rspanel-ctl`
- systemd 单元 `rspanel-agent.service`、`rspanel-server.service`
- 不可登录的系统用户/组 `rspanel`
- `/etc/rspanel/` 下的配置模板（不覆盖已有配置）
- `/var/lib/rspanel/` 状态目录

## 2.1 可选依赖

安装包不会强制预装 Docker 或 Nginx。可在 **容器**、**应用商店** 或 **站点** 页面按需一键安装：面板通过特权 Agent 调用发行版包管理器安装、启用 systemd 服务并校验，已有安装与配置会被保留。

## 3. 启动服务与初始化管理员

安装包默认会启用并启动 `rspanel-agent` 与 `rspanel-server`。检查状态（若你的包策略未自动启用，可手动执行，命令幂等）：

```bash
systemctl status rspanel-agent rspanel-server
sudo systemctl enable --now rspanel-agent rspanel-server

# 生成一次性初始化 token（24 小时有效）
sudo rspanel-ctl setup-token
```

浏览器访问 `http://127.0.0.1:7080`（或你的 HTTPS 反向代理地址），在初始化页面输入 setup token，并创建第一个 **SuperAdmin** 账号与强密码。可立即启用 TOTP 两步验证（也可稍后在个人设置中启用）。初始化完成后 setup 接口永久关闭。

> setup token 只能由本机管理员通过 root/sudo 执行 `rspanel-ctl setup-token` 生成，明文只显示一次，请勿泄露。

## 4. 推荐启用 HTTPS

将面板置于 Caddy/Nginx 等反向代理之后，并保持 7080 仅监听本机。Caddyfile 示例：

```caddy
panel.example.com {
    reverse_proxy 127.0.0.1:7080
}
```

在 `/etc/rspanel/server.toml` 中配置 `public_url` 与 `trusted_proxies`（完整字段见 [configuration.md](configuration.md)，完整 Nginx 示例与 SSE/WebSocket 配置见 [docs/deployment.md](../../deployment.md)）。配置文件权限：`server.toml` 为 `root:rspanel 0640`（含数据库密码时 0600），`agent.toml` 为 `root:root 0600`。

## 5. 升级

使用发行版包管理器安装新版本包（`apt install ./...deb`、`dnf upgrade`、`pacman -U ...`）。升级前请备份 `/var/lib/rspanel/server`（含 `master.key`）与 `/etc/rspanel`。安装包会重启服务；数据库迁移在 server 启动时自动执行，并设计为向后兼容一个版本周期。具体版本注意事项以发布说明为准。

## 6. 卸载

卸载软件包会停止并移除服务、二进制与包内文件；默认保留 `/var/lib/rspanel` 与 `/etc/rspanel` 以防数据丢失。如确需彻底清理：

1. 通过面板或手动移除不再需要的站点、数据库、容器/应用等受管资源。
2. 停止并卸载软件包。
3. 自行备份后删除 `/var/lib/rspanel` 与 `/etc/rspanel`。

除非不再需要面板中任何已加密凭据，否则不要删除 `master.key`。
