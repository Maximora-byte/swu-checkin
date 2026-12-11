# Rust 迁移切换与发布记录（已完成默认切换：`v3.0.0`）

本文档说明 `Maximora-byte/swu-checkin` 从 Python 2.4.1 / Chaquopy / PyInstaller 基线向 Rust 工作区（[PR #104](https://github.com/Maximora-byte/swu-checkin/pull/104) 合入 `7640cdc` → 预发布 [`rust-v2.4.1-pre.1`](rust-v2.4.1-pre.1.md) → 生产切换 [`v3.0.0`](v3.0.0.md)）的架构依据、实测指标对照、兼容保证、四阶段切换路线、平台回滚方案与发布治理边界。

> [!IMPORTANT]
> **Phase C 默认切换已在 [`v3.0.0`](v3.0.0.md) 落地，Phase D Python 归档与纯 Rust 主线收口及纯协议钉钉扫码 / Cookie 兜底随 [`v3.1.0`](v3.1.0.md) 完成**：`.github/workflows/release.yml` 与 `.github/workflows/checkin.yml` 已全面采用原生 Rust 流水线，当前工作区版本为 **3.1.1**（Android **2.0.3 / versionCode=14**）。

---

## 1. Rust Workspace 架构总览

根 `Cargo.toml` 统一管理 7 个成员 crate（`v3.0.0` 起切入主线，当前 `version = "3.1.1"`、`edition = "2024"`、`rust-version = "1.89"`、`[profile.release]` 启用 `opt-level = "z"`、`lto = "thin"`、`codegen-units = 1`、`strip = true`、`panic = "unwind"`）：

| Crate | 职责 | 关键约束与隔离门禁 |
| --- | --- | --- |
| `crates/swu-core` | 纯业务核心：`CheckinStatus`（0–6）、schema v1 `CheckinResult`、上海时区、UTF-16 魔改 DES、CAS/OAuth 发现与 `scraper` HTML5 解析、多身份优先、Fail-Closed API 模型、地理编码与 `coordinate-history.json`、`CheckinService`（最多 1 次提交 POST + 最多 4 次只读回查） | 无平台凭据存储、无 UI 依赖、错误与诊断常量全脱敏 |
| `crates/swu-platform` | 跨平台系统适配：默认路径解析、POSIX `flock` / Windows 0 字节 `LockFileEx`、`status.json` 原子写入与严格读取、`FileTokenStore`、`dpapi.rs`、`keychain.rs`、`linux_creds.rs` | 与 Python 文件格式及内核锁域双向兼容 |
| `crates/swu-ocr` | 本地验证码识别：`ort`（`load-dynamic`）+ `OnceLock` 懒加载、`ORT_DISABLE_TELEMETRY=1`、ITU-R 601 灰度与缩放预处理、`open_regular` + `verify_sha256` + `ocr-manifest.json` 完整性校验 | 受 `scripts/ci/check_ocr_boundary.py` 门禁保护，禁止传入 `swu-notify`、`swu-android-ffi` 与零 OCR CLI |
| `crates/swu-notify` | 独立通知引擎：`O_NOFOLLOW \| O_NONBLOCK` 读 `status.json`、每日每渠道独占 `notify-attempt-*` / `notified-*` 标记、独立进程组超时强杀、Telegram Bot API 与 SMTP 发送 | 不引入 `swu-ocr`、`ort`、`slint` |
| `crates/swu-cli` | 命令行入口：`setup` / `doctor` / `probe` / `run` / `status` / `import-token` / `clear-token` / `notify` / `actions-result` / `admin set-credentials`；`argv[0]` 为 `swu-checkin-notify` 时自动进入 `notify` | 默认 `ocr` feature 可通过 `--no-default-features` 裁剪；`contract-offline` 仅用于 CI 差分对比，发布脚本校验二进制不含测试标记 |
| `crates/swu-desktop` | Windows & macOS 桌面应用：Slint `1.16.1`（`LicenseRef-Slint-Royalty-free-2.0`）声明式界面、后台单任务互斥控制器、忙态关闭保护、`AboutSlint` 署名弹窗 | 受 `scripts/ci/check_slint_boundary.py` 约束仅桌面端引入 Slint；Windows 入口启用 `windows_subsystem = "windows"` 并在启动 Slint 前短路 `--scheduled` / `--self-test` |
| `crates/swu-android-ffi` | Android UniFFI 原生桥接库（替换 Chaquopy/CPython）：导出 `AndroidCheckinClient`、`CaptchaBroker`、`run_environment_probe` | 双 ABI（`arm64-v8a` / `x86_64`）均使用 `-Wl,-z,max-page-size=16384`；保留既有 Kotlin/Compose UI 与 `SecureAccountStore`；绝不含 `swu-ocr` 或 `synthetic-test`（release 构建） |

质量门禁在 `.github/workflows/ci.yml`（`rust-quality`）及各平台独立工作流中执行，包括：`cargo fmt --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace --all-targets`、`scripts/contract/diff_cli.py`（Python vs Rust CLI 离线零差异）、`cargo deny --frozen check`、`check_slint_boundary.py`、`check_ocr_boundary.py` 与 MSRV `1.89.0` 编译检查。

---

## 2. 体积 / GLIBC 预算与实测数据对照

### 2.1 Python v2.4.1 基线（对照组）

`Release preflight and publish` run `47258015880` 实测产物大小：

- Windows x64 Portable ZIP：`169,608,806` bytes
- Windows x64 Setup + bundle artifact：`312,522,380` bytes
- macOS arm64 preview artifact：`167,719,830` bytes
- macOS x86_64 preview artifact：`164,207,655` bytes

### 2.2 Rust 产物实测与目标预算（PR `#104` 合并前全量 9 工作流基线）

> [!NOTE]
> 以下 PR `#104`（提交 `70e4eb6`）CI 实测字节数均**已包含 `ddddocr 1.6.1` 同源 OCR 模型（`common_old.onnx` + `charset.json`）与 ONNX Runtime `1.23.2`（`no-ocr` CLI 与 Android 除外）**，并通过 `Rust release preflight`（Run `47272097509`）全部 10 包体积/哈希/许可门禁（总staged包 `134,938,544` bytes）。

| 平台与产物 | 预算上限 | PR `#104` 实测 artifact 字节数 | 备注与运行 ID |
| --- | --- | --- | --- |
| Windows Portable ZIP | `≤ 35 MiB`（含 OCR） | `20,283,569` bytes（含完整 OCR 模型与 ORT） | Run `47272097349`（相对 Python 缩减约 88%） |
| Windows Setup + bundle artifact | — | `37,808,661` bytes（含完整 OCR 模型） | Run `47272097349`；Inno Setup `6.7.3` `lzma2` 固实压缩 |
| macOS `arm64` preview + CLI artifact | `.app ≤ 35 MiB`，CLI `≤ 6 MiB` | `28,321,842` bytes（含完整 OCR 模型与 `libonnxruntime.dylib` `1.23.2`） | Run `47272097236`（通过 Keychain 探活与 `--self-test`） |
| macOS `x86_64` preview + CLI artifact | `.app ≤ 35 MiB`，CLI `≤ 6 MiB` | `30,299,724` bytes（含完整 OCR 模型与 `libonnxruntime.dylib` `1.23.2`） | Run `47272097236`（通过 Keychain 探活与 `--self-test`） |
| Linux CLI `no-ocr` (`x86_64` / `aarch64`) | `≤ 6 MiB`，`GLIBC_<=2.28` | `2,608,587` bytes (`x86_64`) / `2,522,197` bytes (`aarch64`)，`GLIBC_<=2.28` | Run `47272097509` |
| Linux CLI `with-ocr` (`x86_64` / `aarch64`) | `≤ 25 MiB`，`GLIBC_<=2.28` | `17,865,467` bytes (`x86_64`) / `16,743,937` bytes (`aarch64`)，`GLIBC_<=2.28` | Run `47272097509`（含 `common_old.onnx` + `libonnxruntime.so`） |
| Android dual-ABI debug APK | `≤ 15 MiB` / ABI | `17,041,186` bytes（双 ABI debug APK） | Run `47258015880` / `47272097336` 验证；API 24（4 KB）、API 35（4 KB 与 16 KB）KVM 模拟器全量通过；按设计不含 OCR 与 ORT |

---

## 3. 为什么不向 Git 提交二进制模型与 ONNX Runtime

与直接把 `.onnx` 权重或各平台 `.dll` / `.so` / `.dylib` 提交入仓库相比，本项目采用 **SHA-256 清单固定 + 构建期提取校验 + 运行期防替换校验** 机制：

1. **ONNX Runtime 锁定清单（[`packaging/rust/ort-manifest.json`](../../packaging/rust/ort-manifest.json)）**：
   - 已提交并固定 `Microsoft.ML.OnnxRuntime` `1.23.2` 官方 NuGet 包（`123,371,574` bytes，SHA-256 `25fe172f7fcdf34f2b5b02c8b997f6b88abc282956849d4af4335af23d0c4e4a`）及 `win-x64`、`linux-x64`、`linux-arm64`、`osx-arm64`、`osx-x64` 五组原生动态库精确字节数与 SHA-256。
   - 构建脚本（`scripts/windows/build-rust.ps1`、`scripts/macos/build-rust.sh`、`scripts/linux/build-rust.sh`）下载或读取离线包后核对总包与目标动态库哈希，并连同 NuGet 内附许可/NOTICE 一并提取进 `build-info/licenses/onnxruntime/` 与 `LICENSE-INVENTORY.json`。
2. **OCR 模型锁定清单（[`packaging/rust/ocr-manifest.json`](../../packaging/rust/ocr-manifest.json)）**：
   - 清单固定上游 `ddddocr` `1.6.1` wheel（`75,983,593` bytes，SHA-256 `c7c70f4ae2d0335440ae8b272eea48c9f6888ecef46785fe2311f0c97a133935`）、`common_old.onnx`（`13,606,051` bytes）、`charset.json`（`8210` 项，`57,250` bytes）及 `LICENSE`（`1,098` bytes，MIT）的精确字节数与 SHA-256；打包阶段动态提取并写入 `ocr/ocr-manifest.json` 与 `LICENSE-INVENTORY.json`，避免把大体积模型二进制提交进 Git 历史。
   - 运行时 [`crates/swu-ocr/src/assets.rs`](../../crates/swu-ocr/src/assets.rs) 通过 `open_regular`（POSIX `O_NOFOLLOW | O_NONBLOCK`，Windows `FILE_FLAG_OPEN_REPARSE_POINT` 配合 `GetFileInformationByHandle` 句柄指纹校验）读取模型与 `ocr-manifest.json`，校验不通过立即 fail-closed 返回 `OcrError::AssetIntegrity`。
   - 同时让 Linux `no-ocr` CLI、GitHub Actions `no-ocr` 作业和 Android 客户端保持零模型、零 ORT 依赖。

---

## 4. 跨版本与跨语言兼容保证

以下兼容不变量已由对应源码实现并在 PR `#104` CI 中通过验证：

- **本地状态（`status.json`）**：沿用 `{"date","successful","attempts":[{"at","code","message"}]}`（当日最多 10 条、POSIX `0640` 权限、原子临时文件替换），并兼容 Python 多种 ISO-8601 时间戳格式；`swu-checkin-notify` 与 `swu-checkin` 双向读写互通。
- **坐标持久化日志（`coordinate-history.json`）**：兼容读取 `version: 1`（仅 `source=="school"`）与 `version: 2`（`school` / `map`），写入 `version: 2`（最多 30 条、`sha256(building)` 为 `building_key`、POSIX `0600` 权限、拒绝宽权限与符号链接，保留 Python 兼容浮点指数格式）。
- **认证令牌缓存（`auth-token-cache`）**：路径解析规则与 Python 一致（优先 `SWUDK_STATUS_FILE` 同目录，否则 Windows `%LOCALAPPDATA%\SWUCheckin\auth-token-cache`，POSIX `$XDG_CACHE_HOME/swu-checkin/auth-token-cache` 或 `~/.cache/swu-checkin/auth-token-cache`）；POSIX 强制 `0600` 拒绝宽权限与符号链接，Windows 使用 DPAPI `CRYPTPROTECT_UI_FORBIDDEN (0x1)`。
- **跨语言运行锁双向互斥**：
  - POSIX：Rust 与 Python 均采用 `flock(LOCK_EX | LOCK_NB)`，与 Python `fcntl.flock` 共用内核锁域（严禁混用 `fcntl(F_SETLK)`）。
  - Windows：Rust 在空文件第 0 字节补 `\0` 后调用 `LockFileEx(LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY)`（1 字节范围），与 Python `msvcrt.locking(..., LK_NBLCK, 1)` 双向互斥。
- **Windows 桌面与计划任务**：
  - 沿用 `%LOCALAPPDATA%\SWUCheckin\` 下的 `desktop-credentials.dpapi`（`CRYPTPROTECT_UI_FORBIDDEN = 0x1`，`schema_version = 1`）、`desktop-config.json`、`desktop-last-run.json`。
  - 沿用任务名 `SWUCheckin-Desktop`（`SWUCheckin.exe --scheduled`）与拒绝旧任务 `SWUCheckin-Daily` 的安全检查；`SWUCheckin.exe` 使用 `#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]` 并在入口先短路 `--scheduled`，原地升级后既有的计划任务不会闪出控制台黑框。
  - 安装器 [`packaging/windows/swu-checkin-rust.iss`](../../packaging/windows/swu-checkin-rust.iss) 保持同一 `AppId={C5B931AB-AF09-44E4-877C-4C60C4F1B419}` 与默认目录 `%LOCALAPPDATA%\Programs\SWUCheckin`，卸载仅尝试删除 `SWUCheckin-Desktop` 并完整保留 `%LOCALAPPDATA%\SWUCheckin`。
- **macOS 桌面预览**：
  - 沿用默认文件型钥匙串项（service `io.github.maximora-byte.swu-checkin.desktop-preview`，account `desktop-credentials-v1`），遇重复项只更新不先删后建；认证令牌仅驻留 `MemoryTokenStore`；`--scheduled` 固定退出码 `1`；“关于”弹窗内置 `AboutSlint` 组件（`LicenseRef-Slint-Royalty-free-2.0`）。
- **Android 客户端**：
  - 沿用正式包名 `io.github.maximorabyte.swucheckin`（`v3.0.0` 切至 `2.0.0 / code11`、`v3.0.1` 切至 `2.0.1 / code12`，当前 `v3.1.1` 为 `versionName = "2.0.3"`、`versionCode = 14`、`minSdk = 24`、`targetSdk = 36`），`SecureAccountStore`（AndroidKeyStore AES-256-GCM + AAD，位于 `noBackupFilesDir`）保持不变；同持久证书从 `1.1.4` / `2.0.0` / `2.0.1` / `2.0.2` 覆盖升级可直接解密既有保存账号。

---

## 5. 四阶段切换计划

### Phase A：审查并合并 PR `#104` 至 `main`（已完成，commit `7640cdc`）

- **门禁要求**：
  - PR `#104` 的 `ci.yml`（`linux-quality`、`windows-quality`、`package-quality`、`rust-quality`）、`windows-desktop-rust.yml`、`macos-desktop-rust.yml`、`rust-cli.yml`、`rust-cli-packages.yml`、`android-feasibility.yml` 与 `release-rust-preflight.yml` 已全部绿灯，并在遵守 `protectmain` 线性历史规则的前提下以 Squash 合入 `main`（其余早期样机与历史冲突 Draft PR `#81`、`#93`、`#98`、`#101` 已关闭）。
  - `cargo deny --frozen check`、`check_slint_boundary.py`、`check_ocr_boundary.py` 与 `diff_cli.py` 全部通过。
- **生产不变边界**：
  - 合并至 `main` 后，生产自动签到 `.github/workflows/checkin.yml` 与正式发布 `.github/workflows/release.yml` **继续保持 Python 为默认路径**，不立即切换任何用户的自动调度或 Release 资产。

### Phase B：候选预检、10 包资产审计与线上实机灰度验收（已完成）

- **统一预检与 10 包清单审计**：
  - 运行 [`.github/workflows/release-rust-preflight.yml`](../../.github/workflows/release-rust-preflight.yml) 与 [`scripts/release/stage_rust_assets.py`](../../scripts/release/stage_rust_assets.py)，完成 [`rust-v2.4.1-pre.1`](rust-v2.4.1-pre.1.md) 预发布 10 个分发产物（28 文件同源暂存）及完整 `SHA256SUMS.txt` / 许可清单与 `GLIBC_<=2.28` 门禁。
- **离线验证与主生产服务器实机夜间观察（`2026-12-04`，Ubuntu `aarch64`）**：
  - 在 Windows x64 完成 [`scripts/windows/verify-rust-upgrade.ps1`](../../scripts/windows/verify-rust-upgrade.ps1)（含 OCR 的 Portable/Setup 与从 `v2.4.1` 原地覆盖升级）；在主生产 Ubuntu `aarch64` 服务器部署 `/opt/swu-checkin-rust` 并切换 `swu-checkin.service` 与 `swu-checkin-probe.service`（保留 `/opt/swu-checkin` Python `v2.4.1` 回滚目录与既有 OpenClaw 通知链路）。
  - `21:42:14 CST`：只读探活 `swu-checkin-probe.service` 返回 `Result=success`（`[2] 已签到`）。
  - `21:45:03–21:45:04 CST`：夜间定时正式运行 `swu-checkin.service` 返回 `Result=success`（`ExecMainStatus=0`，`0.269s` CPU，`[2] 已签到`），并在 `/var/lib/swu-checkin/status.json`（`0640`）原子写入当日成功记录。
  - `21:50:00–21:50:10 CST`：OpenClaw `swu-checkin-notify.service` 正常读取上述 `status.json` 并完成当日通报收口（`Result=success`）。

### Phase C：切换默认工作流与正式 Tag 发布（已在 `v3.0.0` 完成）

- **默认切换动作**：
  - [`.github/workflows/checkin.yml`](../../.github/workflows/checkin.yml) 已切换为下载并验证 `SHA256SUMS.txt` 后的 Rust Linux `with-ocr` CLI（当前默认 `v3.1.1`，保留 `workflow_dispatch` 与每日三时段 `schedule`）。
  - [`.github/workflows/release.yml`](../../.github/workflows/release.yml) 已切换为调用 `rust-cli.yml`、`windows-desktop-rust.yml`、`macos-desktop-rust.yml`、`android-feasibility.yml` 并经 `stage_rust_assets.py`（29 文件暂存）生成正式 Draft Release。
  - 工作区统一晋升至 `3.0.0`（Android `2.0.0 / versionCode=11`）并打上 `v3.0.0` tag；随后在 [`v3.0.1`](v3.0.1.md) 修复首次无缓存登录 `Set-Cookie: Expires` 清理问题（Android `2.0.1 / versionCode=12`），主生产服务器切换至 `v3.0.1`；[`v3.1.0`](v3.1.0.md) 进一步合入纯协议钉钉扫码与浏览器 Cookie 应急兜底（Android `2.0.2 / versionCode=13`）；当前 [`v3.1.1`](v3.1.1.md) 适配 2026-12-10 起 `uaaap.swu.edu.cn` 直接 302 完成 CAS OAuth 回调链的新行为并更新 RustSec 依赖（Android `2.0.3 / versionCode=14`）。
  - 全部文档与 [`docs/agent-deployment.md`](../agent-deployment.md)（AI Agent 一键部署协议）已同步刷新至 `v3.1.1`。

### Phase D：Python 归档与纯 Rust 主线收口（已完成，PR `#108`）

- **历史归档保留**：末代 Python `v2.4.1` 源码、旧测试与打包脚本已完整归档于不可变只读分支 `archive/python-v2.4.1` 及标签 [`v2.4.1`](https://github.com/Maximora-byte/swu-checkin/releases/tag/v2.4.1)（连同 [`rust-v2.4.1-pre.1`](rust-v2.4.1-pre.1.md) 保留溯源）；**严禁改写历史归档分支与 Python 版 tag 的原始资产与校验和**。
- **主线清理**：已在 [PR #108](https://github.com/Maximora-byte/swu-checkin/pull/108)（commit `d490754`）从 `main` 移除旧 Python 业务代码及冗余打包/灰度工作流，精简 `pyproject.toml` 与 `uv.lock` 为轻量 CI / 发布校验工具环境；[PR #110](https://github.com/Maximora-byte/swu-checkin/pull/110)（commit `2a46dff`）合入纯协议钉钉扫码与 Cookie 兜底并纳入 `v3.1.0`。

---

## 6. 各平台回滚方案

发生回归、阻塞或用户需要退回 Python v2.4.1 时，按平台执行以下可逆步骤（切勿混用不同版本的锁文件、单元配置或运行目录）：

### 6.1 Linux（`/opt/swu-checkin` systemd 部署）

1. 先停用所有定时器并等待已运行的服务完全结束（不强行中止可能正在提交的请求）：
   ```bash
   sudo systemctl disable --now swu-checkin.timer swu-checkin-notify.timer swu-checkin-rust-notify.timer 2>/dev/null || true
   systemctl is-active swu-checkin.service swu-checkin-probe.service swu-checkin-notify.service swu-checkin-rust-notify.service || true
   ```
2. 将 `/opt/swu-checkin` symlink 原子切回原 Python v2.4.1 release 目录（`<python_release_dir>` 为部署前记录的绝对路径）：
   ```bash
   sudo ln -sfn "<python_release_dir>" /opt/swu-checkin.next
   sudo mv -Tf /opt/swu-checkin.next /opt/swu-checkin
   ```
3. 重装旧版 systemd units 与凭据脚本并重载：
   ```bash
   sudo install -m 0644 /opt/swu-checkin/deploy/systemd/*.service /etc/systemd/system/
   sudo install -m 0644 /opt/swu-checkin/deploy/systemd/*.timer /etc/systemd/system/
   sudo install -m 0755 /opt/swu-checkin/deploy/swu-checkin-set-credentials.py /usr/local/sbin/swu-checkin-set-credentials
   sudo systemctl daemon-reload
   systemd-analyze verify /etc/systemd/system/swu-checkin*.service /etc/systemd/system/swu-checkin*.timer
   ```
4. 运行 `sudo systemctl start swu-checkin-probe.service` 核实 `status.json`、`auth-token-cache` 与 `coordinate-history.json` 读取无误后，再重新启用 `swu-checkin.timer`（如需通知，先参考下方同日去重注意再恢复 `swu-checkin-notify.timer`）。
5. **同日通知去重提醒**：由于 Rust 与 Python 共用 `/var/lib/swu-checkin-notify` 及 `notify-attempt-YYYY-MM-DD[-email]` / `notified-YYYY-MM-DD[-email]` 标记，同日内切换时请保留该目录原标记；若不确定当日是否已发，等到下一个上海日再恢复通知定时器。

### 6.2 Windows（Setup 安装版 / Portable 免安装版）

1. 若当前启用了 `SWUCheckin-Desktop` 计划任务，先在桌面界面关闭任务（并在任务计划程序确认已不存在），然后退出所有 `SWUCheckin.exe` 与 `swu-checkin.exe` 进程。
2. **Setup 版回滚**：卸载 Rust 版（或直接运行）`SWUCheckin-2.4.1-win-x64-Setup.exe`。由于两者共用 `AppId={C5B931AB-AF09-44E4-877C-4C60C4F1B419}`，卸载与重装默认**保留 `%LOCALAPPDATA%\SWUCheckin`** 中的 `desktop-credentials.dpapi`、`auth-token-cache`、`status.json`、`coordinate-history.json` 与 `desktop-config.json`。
   > [!CAUTION]
   > 严禁运行旧脚本部署的 `scripts/windows/uninstall.ps1` 来回滚桌面版，该脚本会递归删除 `%LOCALAPPDATA%\SWUCheckin` 全目录。
3. **Portable 版回滚**：关闭应用后移除 Rust 解压目录，重新完整解压 `SWUCheckin-2.4.1-win-x64-Portable.zip`（保留其完整 `_internal/` 目录）；若需恢复 `SWUCheckin-Desktop` 任务，重新在界面检测并启用，核对任务动作路径指向恢复后的 `SWUCheckin.exe`。

### 6.3 macOS（`.app` 预览）

1. 退出正在运行的 `SWUCheckin.app`，删除 Rust 版 `.app` 后，将 `SWUCheckin-2.4.1-macos15-<arch>-preview.zip`（对应 `arm64` 或 `x86_64`）重新用 `ditto -x -k` 解压放回原位置。
2. 因两次预览构建均采用 ad-hoc 签名，二进制 CDHash 变化可能触发 macOS Keychain 重新弹出访问授权框；这不会删改已存于默认钥匙串的 `io.github.maximora-byte.swu-checkin.desktop-preview` / `desktop-credentials-v1` 凭据项。

### 6.4 Android（`io.github.maximorabyte.swucheckin`）

1. **同证书降级限制**：Android 系统不允许直接通过 `adb install -r` 或系统安装器覆写降级（会报 `INSTALL_FAILED_VERSION_DOWNGRADE`）。
2. 若必须回退至原 Python/Chaquopy 版 `SWUCheckin-1.1.4-android.apk`：须先卸载当前 Rust 版应用，再安装同持久证书签名的 `SWUCheckin-1.1.4-android.apk`。**卸载会清除应用私有存储及 `noBackupFilesDir` 中由 `SecureAccountStore` 保存的加密账号**，因此回滚后首次打开需重新输入并按需保存账号。
3. 切勿把 CI 产出的 `.feasibility` debug APK 当作回滚包或覆盖包使用（包名与签名均不兼容）。

### 6.5 GitHub Actions

1. 若已切换 `.github/workflows/checkin.yml` 或 `.github/workflows/release.yml`：在主分支执行 `git revert <cutover_commit>` 并推送，立即恢复 Python 默认工作流。
2. 若处于 Phase B 灰度阶段：在 GitHub **Actions → 自动签到 (Rust 灰度) → Disable workflow** 停用灰度工作流，并确认原 **自动签到（`checkin.yml`）** 处于启用状态。

---

## 7. 发布治理与合规边界

- **Windows 未签名**：Windows `Setup.exe` 与 `Portable.zip` 均无 Authenticode 代码签名（`BUILD-INFO.json` 明确声明 `"signature": "unsigned"`），可能触发 SmartScreen 或企业终端防护告警；本项目文档与脚本严禁引导用户关闭 SmartScreen、停用安全防护或绕过策略。
- **macOS ad-hoc 签名与未公证**：macOS 15 `arm64` / `x86_64` 产物仅做 `codesign --force --deep --sign -` ad-hoc 签名（`"signature": "ad-hoc; no Developer ID"`、`"notarized": false`），受 Gatekeeper 限制且仍需双架构实体 Mac 干净用户验收；不得向用户提供移除隔离属性或关闭 Gatekeeper 的命令。
- **Android 持久签名密钥离机保管**：CI 仅构建用于测试的 `io.github.maximorabyte.swucheckin.feasibility` debug APK（不得用于正式发布）。正式签名密钥（RSA-4096 PKCS12，公开证书 SHA-256 为 `77ad72b44323fa7917470442e21fb258b5b8bc8a367e87c83ba6fa22d08f811a`）由维护者在仓库外受限 ACL 目录（`%LOCALAPPDATA%\SWUCheckin\ReleaseSigning\Android`）及离机加密 USB 备份盘保管，永不提交至 Git、PR 或 CI Secrets。
- **Slint 与非商业许可合规**：项目本体遵循根 `LICENSE`（`MatchAll 非商业源码共享许可 1.0`，禁止商用）；桌面端（仅 `crates/swu-desktop`）采用 `LicenseRef-Slint-Royalty-free-2.0`，`deny.toml` 明确拒绝 GPL/AGPL 引入；桌面“关于”弹窗内必须保留 [`AboutSlint`](../../crates/swu-desktop/ui/about_slint.slint) 署名组件，且所有发行包内 `LICENSE-INVENTORY.json` 及 Release 说明页均须保留完整署名与许可原文哈希。
