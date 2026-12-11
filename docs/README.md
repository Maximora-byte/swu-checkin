# 文档中心

文档核对日期：2026-12-11。当前最新稳定版为 Rust 原生重写正式版 **[v3.1.1](releases/v3.1.1.md)**（CAS OAuth 直连重定向登录修复与依赖安全更新版；Android **`2.0.3 / versionCode=14`**），此前 [v3.1.0](releases/v3.1.0.md) 为纯协议钉钉扫码与浏览器 Cookie 兜底版、[v3.0.1](releases/v3.0.1.md) 为 CAS Cookie `Expires` 补丁修复版、[v3.0.0](releases/v3.0.0.md) 为首个全端切换版本；末代 Python 源码与文档已归档于分支 `archive/python-v2.4.1` 与标签 [`v2.4.1`](https://github.com/Maximora-byte/swu-checkin/releases/tag/v2.4.1)（[发行说明](releases/v2.4.1.md)），此前 Rust 预发布见 [rust-v2.4.1-pre.1](releases/rust-v2.4.1-pre.1.md)。`main` 当前为纯 Rust 原生工作区与轻量 Python CI/发布脚本；历史发行说明保留当时版本和验收范围，不作为新包或生产部署的证明。

## 用户与部署文档

- **[AI Agent 辅助部署指南](agent-deployment.md)**：给 Antigravity / Claude Code / Codex / OpenClaw 复制使用的安全部署、升级、体检与回滚提示词
- [快速上手](quickstart.md)：下载 `v3.1.1` Rust 原生二进制（或源码运行）到首次只读验证和正式运行
- [CLI 与状态码参考](cli-reference.md)：Rust 原生 CLI 命令、`qr-login` / `import-cookie` / `import-token` 应急授权、通知/Actions 子命令、环境变量、JSON 和退出码（含 `archive/python-v2.4.1` 历史参考）
- [Windows 桌面版与构建指南](windows-desktop.md)：Slint 中文 GUI、内置钉钉扫码/令牌/Cookie 应急登录、无黑框定时模式、`AppId` 原地升级与验收边界
- [Windows 免安装版](windows-portable.md)：ZIP 解压运行、DPAPI 数据边界、OCR 资源与任务路径
- [macOS 桌面预览](macos-desktop.md)：Slint 原生双架构 `.app` + 独立 CLI、内置钉钉扫码/令牌/Cookie 应急登录、可选钥匙串、仅进程内存令牌与未公证限制
- [Android 手动客户端](android-client.md)：Rust UniFFI 原生桥接、16 KB 对齐、人工验证码、加密保存与单次提交
- [Android 运行环境验收](android-feasibility.md)：工具链、模拟器、真机、历史与当前证据
- [Windows 旧脚本指南（已归档）](windows.md)：`v2.4.1` 历史 Python 部署脚本说明（已在 `main` 移除并归档至 `archive/python-v2.4.1`）与向 Rust 桌面版的迁移说明
- [Linux systemd 部署](../DEPLOYMENT.md)：`v3.1.1` Rust 原生二进制部署、专用用户、timer、Telegram/邮件通知、升级与回滚
- [GitHub Actions](../GITHUB_ACTIONS.md)：自动拉取 `v3.1.1` Rust CLI、Secrets、多账号、邮件和延迟边界
- [故障排查](troubleshooting.md)：状态 3/4、钉钉扫码 / `import-cookie` / 临时令牌应急、cache、运行锁与安全报告

## 设计、发布与安全

- [安全模型](security.md)：凭据、TokenStore、提交安全与日志边界
- [OAuth 登录发现](oauth-login-discovery.md)：可信主机、redirect 与回调校验（含纯 HTTP 钉钉扫码与 CAS Cookie 交换链）
- [维护与项目归属](../MAINTAINERS.md)
- **[v3.1.1 正式发行说明](releases/v3.1.1.md)**：CAS OAuth 直连重定向登录修复与依赖安全更新版（Android `2.0.3 / code14`）
- [v3.1.0 正式发行说明](releases/v3.1.0.md)：纯协议钉钉扫码、浏览器 Cookie 应急兜底与纯 Rust 仓库收口版（Android `2.0.2 / code13`）
- [v3.0.1 正式发行说明](releases/v3.0.1.md)：CAS Cookie `Expires` 补丁修复版（Android `2.0.1 / code12`）
- [v3.0.0 正式发行说明](releases/v3.0.0.md)：Rust 全平台原生正式切换与 Android `2.0.0`
- [rust-v2.4.1-pre.1 预发布说明](releases/rust-v2.4.1-pre.1.md)：Phase B Rust 预发布归档记录
- [v2.4.1 正式发行说明](releases/v2.4.1.md)：末代 Python 基线（坐标持久化与三层兜底）
- [v2.1.1 正式发行说明](releases/v2.1.1.md)：MatchAll、Android 1.0.0、安装与升级
- [v2.1.0 预发布说明](releases/v2.1.0.md) / [v2.0.0 发布说明](releases/v2.0.0.md) / [历史发布评估](releases/release-readiness.md)
- [Rust 切换与发布计划](releases/rust-cutover-plan.md)：Rust 工作区架构、预算对照、分阶段切换、回滚与治理边界
- [Rust 跨平台验收清单](releases/rust-acceptance-checklist.md)：Linux、Windows、macOS、Android 与 Actions 分端验收步骤
- [开发、CI 与发布](development.md)：Rust 原生工作区 + 轻量 Python 构建/发布工具结构、离线测试、质量门禁与发布流程
- [贡献指南](../CONTRIBUTING.md)

当前源码面向 **[v3.1.1](https://github.com/Maximora-byte/swu-checkin/releases/tag/v3.1.1)**，开发者统一为 MatchAll，交付 Windows x64（Setup/Portable）、Linux `x86_64`/`aarch64`（`no-ocr`/`with-ocr`）、Android `2.0.3`（持久签名正式 APK）与 macOS 15 双架构预览（`.app` + CLI）。实际最新公开版以 [Latest Release](https://github.com/Maximora-byte/swu-checkin/releases/latest) 为准。

Windows 仍未获得 Authenticode 签名；macOS 为 ad-hoc 签名、未公证预览。Android 正式包使用受保护的持久密钥，CI debug 包只供测试。2026-12-04 晚间已完成主服务器 `aarch64` Rust 实跑闭环（`probe`、`21:45` 定时与 `status.json` 互通通知）；跨平台实机验收进度以发行说明和包内清单为准。部署时不要把不同版本的源码、二进制与 systemd unit 混用。
