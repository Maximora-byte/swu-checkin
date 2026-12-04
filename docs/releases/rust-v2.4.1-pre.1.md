# rust-v2.4.1-pre.1 · Rust 原生重写预发布（MatchAll）

> [!NOTE]
> 本版本通过 GitHub **Pre-release**（`prerelease = true`、`latest = false`）分发，用于 **Phase B 跨平台验收与灰度验证**。当前正式稳定版（`Latest Release`）仍为 Python 基线 [v2.4.1](v2.4.1.md)，生产默认工作流 `.github/workflows/checkin.yml` 与 `.github/workflows/release.yml` 在 Phase B 验收完成前继续保持 Python 默认实现不变。

Rust 重写主干整合 [PR #104](https://github.com/Maximora-byte/swu-checkin/pull/104) 已以线性 Squash 提交（`7640cdc`）合入 `main`，全面对标 v2.4.1 业务核心能力，同时大幅缩减包体积、消除终端黑框并强化离线供应链完整性校验。

---

## 相比 Python v2.4.1 的核心实现与优化

- **7 Crate 模块化 Rust 工作区（Rust `1.89` / Edition `2024`）**：
  - `swu-core` 完整实现状态码 `0–6`、`schema_version=1` JSON、上海时区、UTF-16 魔改 DES、CAS/OAuth 发现与 HTML5 解析、多身份优先级、Fail-Closed 接口解析、`408/412/425/429/5xx` 重试（验证码最多 3 次）、三层坐标解析兜底（`coordinate-history.json`）及最多 1 次提交 + 最多 4 次只读回查。
  - `swu-cli` + `swu-notify` 覆盖全部原版 CLI 子命令（`setup` / `doctor` / `status` / `run` / `probe` / `import-token` / `clear-token`）与通知能力（Telegram / SMTP、每日每渠道独占防重、`actions-result`、`admin set-credentials`），`scripts/contract/diff_cli.py` 离线契约零差异，Linux 二进制严格满足 `GLIBC_<=2.28`。
- **包体积大幅缩减（约 80%–88%）**：
  - Windows x64 Portable ZIP（含完整 OCR 模型与 ONNX Runtime `1.23.2`）由 Python 版约 `169.6 MB` 降至约 `20.3 MB`；
  - macOS 15 `.app` 预览包由约 `164–168 MB` 降至约 `28.3 MB`（`arm64`）/ `30.3 MB`（`x86_64`）；
  - Linux CLI `no-ocr` 仅约 `2.5–2.6 MB`（零 Python/`uv`/virtualenv 依赖），`with-ocr` 仅约 `16.7–17.9 MB`。
- **懒加载 OCR 与运行期供应链防篡改**：
  - `swu-ocr` 采用 `OnceLock` 懒加载 `ONNX Runtime 1.23.2`（`ORT_DISABLE_TELEMETRY=1`），`status`、`notify` 或已持有有效缓存 token 时完全不加载 ORT；
  - `common_old.onnx`（`13,606,051` B）与 `charset.json`（8210 条目，`57,250` B）同源于上游 `ddddocr 1.6.1`，打包期严格校验 SHA-256，运行期通过防符号链接打开（`O_NOFOLLOW` / `FILE_FLAG_OPEN_REPARSE_POINT`）与句柄指纹复核 `ocr-manifest.json`。
- **原生 Slint 桌面界面与无黑框定时调度**：
  - `swu-desktop` 采用 Slint `1.16.1`（`LicenseRef-Slint-Royalty-free-2.0`），“关于”弹窗保留 `AboutSlint` 署名组件；
  - Windows 端使用原生 COM `ITaskService` 探测计划任务（取代旧 Python 子进程调用 PowerShell），入口启用 `windows_subsystem = "windows"` 并在启动界面前短路 `--scheduled`，修复定时运行黑框闪现问题，且安装器沿用同一 `AppId={C5B931AB-AF09-44E4-877C-4C60C4F1B419}`，支持原地覆盖升级并在卸载时保留 `%LOCALAPPDATA%\SWUCheckin`。
- **跨语言数据与运行锁双向兼容**：
  - `status.json`、`coordinate-history.json`、`auth-token-cache`、`desktop-credentials.dpapi`、macOS 默认钥匙串项（`io.github.maximora-byte.swu-checkin.desktop-preview` / `desktop-credentials-v1`）以及 POSIX `flock` / Windows `LockFileEx` 锁均与 Python v2.4.1 保持互通。
- **Android 原生桥接升级（`swu-android-ffi`）**：
  - 源码已全面由 Chaquopy/CPython 迁移至 Rust UniFFI，双 ABI（`arm64-v8a` / `x86_64`）均满足 16 KB 页对齐，保留既有 Kotlin/Compose UI、`FLAG_SECURE` 与 `SecureAccountStore`（AES-256-GCM）。

---

## 本次预发布附带资产

本 Pre-release 的附件均来自 `main` 同源 commit 的 `Rust release preflight` 统一预检校验产出，包含 **10 份平台交付包** 及完整溯源与许可校验文件：

| 平台 | 交付文件 | 说明与预算门禁 |
| :--- | :--- | :--- |
| Windows x64（安装版） | `SWUCheckin-2.4.1-win-x64-Setup.exe` | 内置 OCR 模型与 ONNX Runtime `1.23.2`，**未代码签名** |
| Windows x64（免安装版） | `SWUCheckin-2.4.1-win-x64-Portable.zip` | 内置 OCR 模型与 ONNX Runtime `1.23.2`（`≤ 35 MiB`） |
| macOS 15 Apple Silicon | `SWUCheckin-2.4.1-macos15-arm64-preview.zip`、`swu-checkin-2.4.1-macos15-arm64.tar.gz` | `.app` 含 OCR（`≤ 35 MiB`，ad-hoc 未公证预览）；独立 CLI（`≤ 6 MiB`） |
| macOS 15 Intel | `SWUCheckin-2.4.1-macos15-x86_64-preview.zip`、`swu-checkin-2.4.1-macos15-x86_64.tar.gz` | `.app` 含 OCR（`≤ 35 MiB`，ad-hoc 未公证预览）；独立 CLI（`≤ 6 MiB`） |
| Linux `x86_64` | `swu-checkin-2.4.1-linux-x86_64-no-ocr.tar.gz`、`swu-checkin-2.4.1-linux-x86_64-with-ocr.tar.gz` | `no-ocr ≤ 6 MiB`，`with-ocr ≤ 25 MiB`，`GLIBC_<=2.28`（内含 `swu-checkin-notify` 软链） |
| Linux `aarch64` | `swu-checkin-2.4.1-linux-aarch64-no-ocr.tar.gz`、`swu-checkin-2.4.1-linux-aarch64-with-ocr.tar.gz` | `no-ocr ≤ 6 MiB`，`with-ocr ≤ 25 MiB`，`GLIBC_<=2.28`（内含 `swu-checkin-notify` 软链） |
| 校验与许可清单元件 | `SHA256SUMS.txt`、`RUST-ASSET-MANIFEST.json`、`RUST-METRICS-SUMMARY.json`、`LICENSE` 及各平台 `*-BUILD-INFO.json` / `*-LICENSE-INVENTORY.json` | 全量上层与三方许可、源码 commit 溯源及逐文件 SHA-256 |

> [!IMPORTANT]
> **本次 Pre-release 不附带 Android APK**。CI 仅构建临时证书签名的 `.feasibility` debug 测试包；正式 `io.github.maximorabyte.swucheckin` Release APK 须在持有离机持久签名密钥（公开证书 SHA-256：`77ad72b44323fa7917470442e21fb258b5b8bc8a367e87c83ba6fa22d08f811a`）的受保护环境构建，并通过 `scripts/android/verify_signed_apk.py` 核验后发布。

---

## 预检验证命令

完整跨平台验收步骤见 [Rust 跨平台验收清单](rust-acceptance-checklist.md) 与 [Rust 切换与发布计划](rust-cutover-plan.md)。常用快速校验如下：

```bash
# 1) 全量校验 Pre-release 资产 SHA-256（下载全部资产与 SHA256SUMS.txt 至同一目录）
sha256sum -c SHA256SUMS.txt
```

```powershell
# 2) Windows x64 隔离沙箱预检（测试中文路径解包、OCR 资产、CompanyName 与 --self-test）
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows\verify-rust-upgrade.ps1 `
  -PortableZip .\SWUCheckin-2.4.1-win-x64-Portable.zip `
  -SetupExe .\SWUCheckin-2.4.1-win-x64-Setup.exe `
  -ExpectedVersion 2.4.1
```

3. **GitHub Actions Rust 灰度验证**：在仓库 **Actions → 自动签到 (Rust 灰度) → Run workflow** 中将 `release_tag` 填为 `rust-v2.4.1-pre.1`，分别验证 `no-ocr` 与 `with-ocr`（仅在本人账号授权且符合校规时触发）。

---

## 升级、回滚与保留边界

- **兼容与回滚**：桌面与 Linux 状态目录可与 Python v2.4.1 平滑过渡；如需回退，按 [切换计划第 6 节](rust-cutover-plan.md#6-各平台回滚方案) 按平台切回（切勿对桌面数据目录运行旧脚本版 `uninstall.ps1`，以免误删 `%LOCALAPPDATA%\SWUCheckin`）。
- **尚未完成的验收边界**：
  - Windows 安装包与便携版仍无 Authenticode 代码签名；
  - macOS 预览仍为 `ad-hoc` 签名且未通过 Apple 公证；
  - 真实学校账号在线登录/验证码/签到闭环、干净 Windows 10/11 覆盖升级与中文输入法、原生 `arm64`/`x86_64` 实体 Mac 干净用户测试，以及 API 35 16 KB Android 真机持久签名包覆写升级仍在 Phase B 实测队列中；
  - 本工具沿用学校接口记录的寝室坐标，不测量真实 GPS，仅可在本人确实在寝且符合学校规定时执行正式签到。
