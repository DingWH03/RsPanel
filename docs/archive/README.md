# 历史归档（只读）

本目录保存 RsPanel 按版本/主题压缩后的验收摘要、检视结论与发布过程记录，仅用于追溯，**不作为当前事实源**。当前事实以代码、[features.md](../features.md)、[roadmap.md](../roadmap.md)、[architecture.md](../architecture.md) 与模块文档为准。

## 命名约定

- 里程碑/版本验收摘要：`vX.Y.Z-review.md` 或 `mN-acceptance.md`（例如 `m1-acceptance.md`）。
- 主题归档：`<主题>-<年份>.md`（例如 `security-audit-2026.md`）。
- 每个归档文件开头写明日期、对应版本/commit、范围与验证环境；完成后不再修改（勘误以新文件追加）。

## 当前状态

- [2026-12-31-v0.1.0-performance.md](2026-12-31-v0.1.0-performance.md)：v0.1.0 性能基线记录（Debian 12 arm64 本地采样）。
- [2026-12-31-v0.1.0-release.md](2026-12-31-v0.1.0-release.md)：v0.1.0 发布验收记录（Release Actions、产物、跨发行版/架构 E2E 与未覆盖项）。
- [2026-12-31-v0.1.1-release.md](2026-12-31-v0.1.1-release.md)：v0.1.1 修订版发布验收记录（登录 CSRF 修复与重新验证）。
