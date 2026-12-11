# SWU 查寝打卡（MatchAll 独立维护版 · `v3.1.1` Rust 原生版）

[![CI](https://github.com/Maximora-byte/swu-checkin/actions/workflows/ci.yml/badge.svg)](https://github.com/Maximora-byte/swu-checkin/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Maximora-byte/swu-checkin)](https://github.com/Maximora-byte/swu-checkin/releases/latest)
[![License](https://img.shields.io/github/license/Maximora-byte/swu-checkin)](LICENSE)

西南大学钉钉查寝工具，现已正式切换为 **Rust 原生跨平台工作区（`v3.1.1`，Android `2.0.3`）**：涵盖独立 Linux/macOS/Windows CLI 与通知器、Slint 原生 Windows 桌面版 / macOS 桌面预览版、UniFFI 原生 Android 手动客户端、Linux systemd timer 与 GitHub Actions 自动调度。全端共用严格 `Fail-Closed` 的认证与签到业务核心，安装包体积相比原 Python 基线缩减 **80%–88%**。

> [!IMPORTANT]
> 这是由 [MatchAll](https://github.com/Maximora-byte) 独立维护的非官方社区项目，源自 [Sorynthia/swu-checkin](https://github.com/Sorynthia/swu-checkin)。MatchAll 自有源码、原创应用标志和界面线条图标采用非商业许可（根 [`LICENSE`](LICENSE)），桌面端 UI（仅 `crates/swu-desktop`）采用 `Slint Royalty-free 2.0`，上游与三方依赖保留各自开源许可。路线、发布和支持均由当前仓库独立负责；它不代表西南大学、钉钉或原上游作者。

---

## AI Agent 辅助部署（推荐）

想直接让你的 AI Agent（**Antigravity / Claude Code / Codex / OpenClaw / Cursor**）帮你检查环境、下载校验、安装或从旧版无缝升级？

👉 直接打开 **[AI Agent 辅助部署指南（`docs/agent-deployment.md`）](docs/agent-deployment.md)**，复制对应场景的提示词发给你的 Agent 即可（内建安全防泄密、SHA-256 核验、只读 probe 先行与回滚保护规范）。

---

## 核心特性与 Rust 架构优化

- **单文件零依赖交付，体积缩减 80%–88%**：Windows 含 OCR 便携版 ≤ 35 MiB、Linux 含 OCR CLI ≤ 25 MiB（零 OCR 版仅 ~2.6 MiB）、macOS `.app` 含 OCR ≤ 35 MiB、Android 剥离 Chaquopy/CPython 改为 16 KB 页对齐 Rust UniFFI，彻底无需在终端部署 Python、`uv` 或虚拟环境。
- **懒加载 OCR 与运行期供应链防篡改**：桌面端与 `with-ocr` CLI 内置 `ddddocr 1.6.1` 同源模型与 `ONNX Runtime 1.23.2`（`OnceLock` 按需懒加载，`status`、`notify` 或已持有有效缓存 token 时完全不加载 ORT），打开模型前强制执行防符号链接句柄检查与 `SHA-256` 校验。
- **原生桌面与无黑框定时调度**：Windows / macOS 采用 Slint `1.16.1` 中文原生窗口；Windows 通过原生 COM `ITaskService` 探测计划任务并在入口短路 `--scheduled`，彻底消除定时触发控制台黑框，并与 `v2.4.1` 共用安装 ID 和 `%LOCALAPPDATA%\SWUCheckin` 凭据目录。
- **内置无浏览器应急授权（CLI / 桌面端）**：CLI 新增 `qr-login`（纯终端 UTF-8 二维码扫码，单次上限 120 秒）与 `import-cookie`（适配 Safari 与短信/邮箱验证码登录，仅内存提取白名单 CAS Cookie 换取令牌后立即丢弃），Windows / macOS 桌面端内置「钉钉扫码登录」、「导入令牌/Cookie…」与「清除临时令牌」。均纯 HTTPS 直连并校验 `student_id == SWUDK_USERNAME`，绝不自动读取系统浏览器 Cookie 数据库；所得 `fighter-auth-token` 实测有效期约 **2 小时**，仅作学校统一认证故障期应急，日常定时仍应使用账号密码。
- **跨版本兼容与安全边界**：
  - 提交后严格回读学校接口确认，HTTP 200 不会直接判为成功；
  - 动态发现并校验 SWU OAuth/CAS 登录链，异常主机/重定向/结构均 Fail-Closed；
  - 日志全脱敏，严禁输出账号、密码、验证码、token、ticket、OAuth 回调或宿舍坐标；
  - Rust 与 Python `v2.4.1` 共享同一套 `status.json`（`0640`）、`coordinate-history.json`（`0600`）、`auth-token-cache` 和跨进程锁（POSIX `flock` / Windows `LockFileEx`），支持无缝升级与分钟级回滚。

---

## 版本与下载

当前源码与最新正式版为 **`v3.1.1 · MatchAll`**（Android **`2.0.3 / versionCode=14`**），下载见 **[Latest Release](https://github.com/Maximora-byte/swu-checkin/releases/latest)**，完整变更与修复细节见 **[v3.1.1 发布说明](docs/releases/v3.1.1.md)**、[v3.1.0 发布说明](docs/releases/v3.1.0.md)、[v3.0.1 发布说明](docs/releases/v3.0.1.md) 与 [v3.0.0 发布说明](docs/releases/v3.0.0.md)。末代 Python 实现与历史脚本已归档至分支 `archive/python-v2.4.1` 与标签 [`v2.4.1`](https://github.com/Maximora-byte/swu-checkin/releases/tag/v2.4.1)（连同 `rust-v2.4.1-pre.1` 作为历史/回滚归档保留）。

| 平台 | 推荐下载文件名 | 说明 |
| --- | --- | --- |
| **Windows 10/11 x64（安装版）** | `SWUCheckin-3.1.1-win-x64-Setup.exe` | 内置 OCR 与 CLI、DPAPI 保存、可选 `SWUCheckin-Desktop` 无黑框定时；未代码签名，详见 [桌面指南](docs/windows-desktop.md) |
| **Windows 10/11 x64（免安装版）** | `SWUCheckin-3.1.1-win-x64-Portable.zip` | 全部解压即可运行；与安装版共用用户目录和锁，详见 [免安装指南](docs/windows-portable.md) |
| **macOS 15（预览版）** | `SWUCheckin-3.1.1-macos15-{arm64,x86_64}-preview.zip`<br>`swu-checkin-3.1.1-macos15-{arm64,x86_64}.tar.gz` | 原生分架构 `.app`（含 OCR）与独立 CLI；可选系统钥匙串、内存 token、无后台任务、ad-hoc 未公证预览，详见 [macOS 指南](docs/macos-desktop.md) |
| **Linux 服务器 / CLI** | `swu-checkin-3.1.1-linux-{x86_64,aarch64}-with-ocr.tar.gz`<br>`swu-checkin-3.1.1-linux-{x86_64,aarch64}-no-ocr.tar.gz` | `GLIBC_<=2.28`，含 `swu-checkin` 与 `swu-checkin-notify`（Telegram Bot API / SMTP）；详见 [服务器部署](DEPLOYMENT.md) |
| **Android 7.0+（64 位）** | `SWUCheckin-2.0.3-android.apk` | Rust UniFFI 驱动（`arm64-v8a` / `x86_64`，16 KB 页对齐），人工验证码、Keystore 加密保存、先查再手动提交；可从 `1.1.4` / `2.0.0` / `2.0.1` / `2.0.2` 覆盖升级，详见 [Android 指南](docs/android-client.md) |

> 仅公开发布页中列出的文件为官方交付资产，下载后务必用同页 `SHA256SUMS.txt` 核对哈希。本工具沿用学校记录的寝室坐标，不测量真实 GPS，仅可在本人确实在寝且符合学校规定时启用正式签到。

---

## 选择运行方式

| 场景 | 推荐方式 | 特点 |
| --- | --- | --- |
| 想让 AI Agent 全自动帮你部署 | [AI Agent 辅助部署](docs/agent-deployment.md) | 复制提示词即可安全完成下载校验、部署/升级与只读探活 |
| 先在本机验证账号与接口 | [快速上手（CLI）](docs/quickstart.md) | 下载单文件 CLI 或从源码编译，`setup` / `probe` 只读检查后再正式 `run` |
| 长期在线 Linux 主机 | [Linux systemd 部署](DEPLOYMENT.md) | Rust 原生二进制、`GLIBC_<=2.28`、隔离权限、晚间三次调度、可选 Telegram/邮件汇总 |
| Windows 中文窗口 / 自动任务 | [Windows 桌面版](docs/windows-desktop.md) | 独立 EXE（≤ 35 MiB）、默认不联网、无黑框 `--scheduled`、可原地升级 |
| macOS 中文窗口预览 | [macOS 桌面预览](docs/macos-desktop.md) | 原生分架构 `.app`、系统钥匙串保存、无后台任务、ad-hoc 未公证 |
| Android 手机手动操作 | [Android 客户端](docs/android-client.md) | 人工验证码、防截屏加密保存、先查询再确认提交、无后台任务 |
| 无自己服务器 | [GitHub Actions](GITHUB_ACTIONS.md) | fork 即用，自动拉取 `v3.1.1` Rust CLI 运行；支持多账号与邮件告警（cron 可能有延迟） |

---

## 常用 CLI 命令

Linux / macOS 解压发行包中的 `bin/swu-checkin`，或 Windows 安装目录下的 `swu-checkin.exe`：

```bash
swu-checkin setup          # 交互式只读配置检查，不保存密码
swu-checkin doctor         # 7 项只读诊断，不读写 token cache
swu-checkin probe          # 登录并只读检查当前业务状态，不提交
swu-checkin run            # 正式签到；有瞬时失败重试和运行锁
swu-checkin status         # 只读本地状态文件，不发网络请求
swu-checkin qr-login       # 终端绘制钉钉二维码扫码登录（≤120 秒），校验学号后写入缓存
swu-checkin import-cookie  # 交互读取浏览器 CAS Cookie 换取令牌（仅内存使用、不落盘）
swu-checkin run --json     # 完成业务执行时输出 schema v1 JSON
swu-checkin probe --json   # probe 的 schema v1 JSON，不提交签到
```

完整参数、环境变量、JSON 字段和退出码（`0`–`6`）语义见 [CLI 与状态码参考](docs/cli-reference.md)。

---

## 状态码一览

| 代码 | 含义 | 正式签到是否正常终态 |
| ---: | --- | :---: |
| 0 | 今日无签到记录 | 否 |
| 1 | 签到成功 | 是 |
| 2 | 今日已签到 | 是 |
| 3 | 账号或密码验证失败 | 否 |
| 4 | 网络错误或服务端数据异常 | 否 |
| 5 | 请假中，跳过签到 | 是 |
| 6 | probe 检测到待签到任务，未提交 | 仅 probe 正常 |

状态 `4` 为 Fail-Closed 聚合状态，诊断仅记录脱敏固定分类（`请求超时`、`连接异常`、`HTTP 503`、`业务码已返回`、`响应结构异常`），不落盘敏感响应正文。排查指南见 [故障排查](docs/troubleshooting.md)，安全架构见 [安全模型](docs/security.md) 与 [OAuth 登录发现说明](docs/oauth-login-discovery.md)。

---

## 从源码构建与质量门禁

```bash
# 1. Rust 工作区校验（MSRV 1.89）
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
cargo +1.89.0 check --locked --workspace
cargo deny --frozen check

# 2. CI / 发布工具与多语言回归测试（uv 0.12.15 + Python 3.13）
uv sync --locked --all-groups --python 3.13
uv run --locked pytest -q
uv run --locked ruff check .
uv run --locked ruff format --check .
uv run --locked mypy scripts/release/stage_rust_assets.py scripts/release/verify_release_tag.py scripts/rust/prepare_ocr_assets.py tests/test_rust_release_staging.py
uv lock --check
```

开发规范、CI 门禁与 Release 发布流程详见 [开发、CI 与发布](docs/development.md)、[Rust 切换计划](docs/releases/rust-cutover-plan.md) 与 [跨平台验收清单](docs/releases/rust-acceptance-checklist.md)。

---

## 文档导航

- **[AI Agent 辅助部署指南](docs/agent-deployment.md)**：给 AI Agent 使用的标准化安全部署与升级提示词
- [快速上手](docs/quickstart.md) / [CLI 与状态码参考](docs/cli-reference.md)
- [Windows 桌面版](docs/windows-desktop.md) / [Windows 免安装版](docs/windows-portable.md) / [旧脚本迁移](docs/windows.md)
- [macOS 桌面预览](docs/macos-desktop.md) / [Android 手动客户端](docs/android-client.md) / [Android 运行环境验收](docs/android-feasibility.md)
- [服务器部署（systemd）](DEPLOYMENT.md) / [GitHub Actions 指南](GITHUB_ACTIONS.md)
- [故障排查](docs/troubleshooting.md) / [安全模型](docs/security.md) / [OAuth 登录发现](docs/oauth-login-discovery.md)
- [v3.1.1 发布说明](docs/releases/v3.1.1.md) · [v3.1.0 发布说明](docs/releases/v3.1.0.md) · [v3.0.1 发布说明](docs/releases/v3.0.1.md) · [v3.0.0 发布说明](docs/releases/v3.0.0.md) · [v2.4.1（末代 Python）](docs/releases/v2.4.1.md) · [Rust 切换计划](docs/releases/rust-cutover-plan.md) · [跨平台验收清单](docs/releases/rust-acceptance-checklist.md)
- [开发、CI 与发布](docs/development.md) / [贡献指南](CONTRIBUTING.md) / [维护与归属](MAINTAINERS.md)

## 支持、署名与许可证

- 权威仓库：[Maximora-byte/swu-checkin](https://github.com/Maximora-byte/swu-checkin)
- 版本发布：[GitHub Releases](https://github.com/Maximora-byte/swu-checkin/releases)
