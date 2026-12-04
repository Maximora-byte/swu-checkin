# 开发、CI 与发布

本页面向本仓库的贡献者与维护者，说明当前 `main` 的代码边界、可执行检查与交付渠道。使用说明从 [文档中心](README.md) 开始；提交要求见 [贡献指南](../CONTRIBUTING.md)。所有验证示例均应使用自己审阅过的代码，不要把真实凭据注入构建、单元测试或 PR 工作流。

## 1. 版本与分发边界

当前源码面向 [`v3.0.1`](https://github.com/Maximora-byte/swu-checkin/releases/tag/v3.0.1)，开发者为 **MatchAll**，所有默认分发与 CI/CD 流水线已全面切换为**原生 Rust 工作区**：Rust CLI / Windows Desktop / macOS Desktop / Python 兼容层统一为 **3.0.1**（`channel = "stable"`），Android 客户端为 **2.0.1 / versionCode=12**（UniFFI 原生绑定）。见 [v3.0.1 发布说明](releases/v3.0.1.md) 与 [Rust 迁移切换计划](releases/rust-cutover-plan.md)。实际最新公开版以 [Latest Release](https://github.com/Maximora-byte/swu-checkin/releases/latest) 为准，版本 PR、tag 和草稿均不代表已经公开。

- `Cargo.toml`、`Cargo.lock`、`pyproject.toml`、`src/swu_checkin/__init__.py` 与 `uv.lock` 的项目版本同步为 **3.0.1**；Android 独立版本为 **2.0.1 / versionCode=12**。
- Windows 安装器 Publisher、EXE 公司信息与 Slint 窗口，Android 使用说明/清单，以及 macOS 应用信息均显示 **MatchAll**。
- 原始 LICENSE、第三方许可（含 Slint `LicenseRef-Slint-Royalty-free-2.0`、`ddddocr 1.6.1` MIT、ONNX Runtime `1.23.2`）、仓库地址、应用 ID 和 Android 持久签名不因架构切换而重写。
- Windows 仍未获得 Authenticode 签名，macOS 15 仍为 ad-hoc 签名且未公证（继续标为 preview）；支持边界按平台指南说明。

GitHub Release 资产、临时 Actions artifact 和源码 checkout 是不同交付物。不要用历史资产或旧 commit 的绿色结果证明当前源码可交付；后续版本必须选择新的 tag，协调版本、对应构建和发布门槛。Windows、macOS、Android 与 Linux/Agent 部署边界分别见 [桌面版指南](windows-desktop.md)、[macOS 指南](macos-desktop.md)、[Android 指南](android-client.md) 与 [AI Agent 部署指南](agent-deployment.md)。

## 2. 代码结构

| 目录/模块 | 主要职责 |
| --- | --- |
| [`Cargo.toml`](../Cargo.toml)、[`deny.toml`](../deny.toml) | Rust 2024 工作区总控（`version = "3.0.1"`、`MSRV 1.89`）与许可证/依赖安全审计 |
| [`crates/swu-core`](../crates/swu-core/) | Rust 纯业务核心：状态机、schema v1、`scraper` CAS/OAuth 解析、UTF-16 魔改 DES、坐标日志、有限提交回查 |
| [`crates/swu-platform`](../crates/swu-platform/) | 跨平台系统适配：`flock`/`LockFileEx` 运行锁、Windows DPAPI、macOS Keychain、Linux 权限与状态持久化 |
| [`crates/swu-ocr`](../crates/swu-ocr/) | 本地 OCR：`ort` 动态加载、`common_old.onnx` + `charset.json` 完整性校验（与 `ddddocr 1.6.1` 同源） |
| [`crates/swu-notify`](../crates/swu-notify/) | 独立通知引擎：Bot API Telegram 与 SMTP 发送、原子防重文件标记、只读状态读取 |
| [`crates/swu-cli`](../crates/swu-cli/) | 原生 CLI：`setup` / `doctor` / `probe` / `run` / `status` / `notify` / `admin set-credentials`（含 `no-ocr` 变体） |
| [`crates/swu-desktop`](../crates/swu-desktop/) | Windows & macOS 桌面应用：Slint `1.16.1` UI、后台状态控制器、`AboutSlint` 署名弹窗 |
| [`crates/swu-android-ffi`](../crates/swu-android-ffi/) | Android UniFFI 原生绑定：双 ABI `libswu_android_ffi.so`（16 KB 页对齐），取代 Chaquopy/CPython |
| [`src/swu_checkin/`](../src/swu_checkin/) | Python 兼容与行为契约参考实现（`cli.py` / `service.py` / `auth.py` / `desktop.py` 等），用于回归对比与回滚基准 |
| [`deploy/`](../deploy/) | Linux systemd units、Rust/Python 部署切换器、凭据录入与 Unix 权限校验 |
| [`scripts/rust/`](../scripts/rust/)、[`packaging/rust/`](../packaging/rust/) | ONNX Runtime / ddddocr SHA-256 锁定清单、Linux/Cross 构建与 GLIBC/许可核对 |
| [`scripts/windows/`](../scripts/windows/)、[`packaging/windows/`](../packaging/windows/) | `build-rust.ps1`、Inno Setup `swu-checkin-rust.iss`、安装与原地升级验证 |
| [`scripts/macos/`](../scripts/macos/)、[`packaging/macos/`](../packaging/macos/) | `build-rust.sh` 原生 `.app` + CLI 打包与 Keychain/OCR 检查 |
| [`android/`](../android/)、[`scripts/android/`](../scripts/android/) | Compose 客户端、UniFFI Kotlin 绑定、`build-rust-jni.ps1`、`build-signed-preview.ps1` 与精确 APK 验证 |
| [`scripts/contract/`](../scripts/contract/)、[`scripts/ci/`](../scripts/ci/) | Python vs Rust CLI 零差异契约测试 (`diff_cli.py`)、Slint/OCR 边界检查 (`check_*_boundary.py`) |
| [`scripts/release/`](../scripts/release/)、[`tests/`](../tests/) | `stage_rust_assets.py`（29/34 包暂存）、版本校验与多语言单元测试套件 |

业务修改优先落在共享服务与模型层，不应在 GUI、Actions 或计划任务中复制一套弱化校验的签到实现。正式提交使用学校返回的宿舍信息；程序不测量真实 GPS，不证明本人在寝。不得新增位置伪造、反检测、认证绕过或敏感日志，安全约束见 [安全模型](security.md)。

### 手工验证码前端接入

共享认证入口 `authenticate_token(username, password, timeout, *, captcha_provider=None)` 支持可选的同步回调 `Callable[[bytes], str | None]`（位于 `swu_checkin.login`，旧模块名 `get_info` 保留为别名）；已弃用的兼容入口 `get_token` 接受相同的关键字参数，失败仍返回空字符串。可用 `functools.partial(authenticate_token, captcha_provider=callback)` 作为现有 `CheckinService(token_provider=...)` 的认证函数，不应在前端复制 OAuth/CAS 流程。

- 回调只收到当前验证码图片的原始 bytes；图片由核心通过当前登录的同一个 `requests.Session` 获取，回调不接收账号、密码、cookie 或认证 URL
- 回调返回至少 3 位 ASCII 字母/数字答案；返回 `None` 表示取消。空值、无效答案、空图片与回调异常（包括 UI 超时）均以 `CAPTCHA_FAILED` 终止本次认证，不提交登录、不回退到 OCR，也不触发服务层完整登录重试
- 回调在认证调用线程同步执行。前端必须在工作线程调用认证，并自行限制等待用户输入的时间、处理关闭/取消与释放图片；网络 `timeout` 不会中断同步 UI 回调
- 仅服务端明确拒绝验证码才重新获取图片并调用回调；仍使用原登录会话和服务端发现的表单，最多提交 3 次。网络错误、账号密码拒绝、无 ticket 或不可信跳转不会在此循环中重新提示。服务层既有网络重试策略不变，新完整尝试必须重新发现登录流程和获取图片
- 回调不改变可信 HTTPS 主机、跳转、state、ticket、响应结构或正式签到权限边界。图片和答案不得写入日志、磁盘或诊断报告
- 未提供回调时 CLI/Windows desktop 仍使用既有 OCR 和有限重试。`ddddocr`、Pillow 及其 ONNX 依赖仅在使用 OCR 时导入；生产依赖声明和锁文件未变，手工前端需自行配置其平台打包依赖

Android 手动客户端已经通过这一接口接入共享认证流程，不打包 OCR/ONNX。前端接入接口本身不会提供 UI、安全存储或生命周期管理；新增前端仍必须独立验证取消、重复触发、凭据存储与平台生命周期，也不会因此取得后台签到权限。

## 3. 本地开发与离线业务检查

从仓库根目录运行。CI 使用 Rust **1.89+**（MSRV 严格固定为 `1.89.0`）、uv **0.12.15** 和 Python **3.13**。安装工具链/依赖可能联网，但所有离线检查均禁止登录学校账号或提交真实签到：

```bash
# 1. Rust Workspace 检查与契约门禁
cargo fmt --all -- --check
cargo clippy --locked --offline --workspace --all-targets -- -D warnings
cargo test --locked --offline --workspace
cargo deny --frozen check
cargo +1.89.0 check --locked --offline --workspace

# 2. Python 契约、边界与文档回归测试
uv python install 3.13
uv sync --locked --all-groups --python 3.13
uv run --locked pytest -q
uv run --locked ruff check .
uv run --locked ruff format --check .
uv run --locked mypy src/swu_checkin
uv run --locked python scripts/ci/check_slint_boundary.py
uv run --locked python scripts/ci/check_ocr_boundary.py
uv run --locked python scripts/contract/diff_cli.py
uv lock --check
```

`--locked` 在项目与锁文件不一致时失败。变更依赖应作为单独、可审查的修改同时更新 `Cargo.toml`/`Cargo.lock`（及 `deny.toml` 审查）或 `pyproject.toml`/`uv.lock`。

无网络业务 smoke 入口：

```bash
cargo run --locked -p swu-cli -- --help
cargo run --locked -p swu-cli -- status --help
uv run --locked swu-checkin --help
```

`setup`、`doctor`、`probe` 是不提交签到的在线诊断，不属于离线测试；`run`、无子命令兼容入口和 `--scheduled` 可能正式提交，不应用作构建 smoke。JSON 适配器、服务与 GUI 状态机测试应使用合成数据或模拟依赖。

### Windows 检查

工作流 shell 分支的离线回归需要 Git for Windows 的 Bash；测试从当前 `git.exe` 所在安装目录选择 `bin/bash.exe`，避免 Windows 把 `bash` 解析为 WSL 启动器而丢失模拟环境变量。Windows CI 同样执行这组回归。

基础 PowerShell 脚本检查（可在已安装 PowerShell 7 的 Linux 上运行）：

```powershell
./tests/windows/test_windows_scripts.ps1
```

在一次性 Windows 测试环境，分别用 Windows PowerShell 5.1 与 PowerShell 7 运行：

```powershell
.\tests\windows\test_windows_scripts.ps1 -WindowsIntegration
uv run --locked pytest -q .\tests\test_runtime_lock.py
uv run --locked python .\tests\windows\python_dpapi_smoke.py
```

`-WindowsIntegration` 会用随机测试值验证 DPAPI，并注册、查询、清理一个 `SWUCheckin-CI-<随机值>` 临时任务；任务只运行 `exit 0`，不含真实账号、不调用学校接口。它不是完全只读检查，不应在不允许创建临时任务的环境中运行。Linux mock 通过不能替代 Windows DPAPI、跨进程锁或任务计划程序集成验证。

### workflow、systemd 与权限检查

Linux CI 还执行以下类型检查：

- actionlint `v1.7.7` 校验所有 `.github/workflows/*.yml`
- `systemd-analyze verify` 校验 service/timer，需要预先存在专用用户、占位可执行文件和环境文件，完整准备步骤见 [`ci.yml`](../.github/workflows/ci.yml)
- `deploy/verify-state-permissions.sh` 需要 root、运行中的 systemd 和 `swu-checkin` 用户；它在临时目录验证状态 `0640`、同组读取/写通知标记、无关用户读取被拒绝
- 导出锁定的生产依赖，再运行 `pip-audit`；漏洞数据库查询需要网络

```bash
go run github.com/rhysd/actionlint/cmd/actionlint@v1.7.7 .github/workflows/*.yml
uv export --locked --no-dev --no-emit-project --format requirements-txt \
  | uv run --locked pip-audit -r /dev/stdin
```

不要在生产机上照搬 CI 的占位文件准备步骤，它会覆盖安装路径。systemd/DAC 检查应在一次性 Linux VM/runner 运行；无 systemd 的容器不能声称已完成该集成验证。

## 4. 普通 CI 的门禁

[`ci.yml`](../.github/workflows/ci.yml) 在所有 PR 和 `main` push 触发，没有 Markdown 路径排除规则。`changes` 使用 [`ci_preview_scope.py`](../scripts/ci_preview_scope.py) 选择检查范围：仅作者身份精确匹配可信 ImgBot、且只原地修改五个白名单预览 PNG 时走图片门禁；新增、删除、重命名、混入其他文件或其他作者均走完整检查。PR 的选择器、像素验证器及其测试从事件记录的基线提交运行，待审提交仅提供待比较的 Git 对象。修改 CI 脚本、工作流或测试均走完整检查。工作流定义自身的变更仍需由 GitHub 规则集要求独立审核或使用受保护的必需工作流。默认权限为 `contents: read`；Linux job 另有 Codecov OIDC 所需 `id-token: write`，不需要学校账号 Secrets。

| job | 执行内容 |
| --- | --- |
| `changes` | 验证事件、ImgBot 身份与实际 Git 文件差异，输出 `preview_only` |
| `preview-quality`（仅图片路径） | 预览验证器的接受/拒绝用例，以及实际像素和颜色配置无损检查 |
| `linux-quality`（Ubuntu 24.04） | 全部 pytest（生成 coverage + Codecov OIDC 上传）、Ruff lint/format、mypy、PowerShell 基础检查、actionlint、systemd unit 校验、真实 Unix DAC 检查与锁定生产依赖审计 |
| `rust-quality`（Ubuntu 24.04 + Windows） | Rust fmt、clippy `-D warnings`、workspace 全部 unit/parity 测试、`diff_cli.py`（Python vs Rust CLI 契约一致性）、Slint/OCR 边界检查、cargo-deny 许可/安全审计与 MSRV `1.89.0` 编译验证 |
| `windows-quality`（windows-latest） | PowerShell 5.1/7 集成检查；locked 非 editable CLI 安装验证；Windows 跨进程锁、ctypes DPAPI smoke 与 Git for Windows Bash 的 Actions 分支回归 |
| `package-quality`（Ubuntu 24.04） | 构建 Python 兼容 wheel/sdist、检查归档内容，并在干净环境安装验证版本/CLI |
| `quality` | `always()` 汇总；要求 `changes` 成功，图片路径要求 `preview-quality` 成功，常规路径要求 `linux-quality`、`rust-quality`、`windows-quality`、`package-quality` 全部成功 |

`quality` **不包含** 各平台原生桌面、Android 或 Release 打包资产的完整构建 job。是否触发原生平台预检由 `release.yml` 与 `release-rust-preflight.yml` 的路径规则统一调度。

## 5. Rust 与多平台协同 Release（`v3.0.0`）

自 `v3.0.0` 起，[`release.yml`](../.github/workflows/release.yml) 默认使用**全原生 Rust 流水线**（Python wheel/sdist 的 `uv build` 与 `verify_artifacts.py` 仍在 `ci.yml` 的 `package-quality` 中持续回归以保兼容，但不再作为主 Release 下载推荐包）：

1. **Preflight（`rust-release-preflight`）**：在 PR、手动 `workflow_dispatch` 与 `v*` tag push 触发；核验版本号、工作区与 `docs/releases/v<version>.md`，tag 发布时强制要求 `tag` 已合入 `origin/main` 线性历史。
2. **并行原生构建**：在同一精确 `github.sha` 下通过 `workflow_call(ref)` 协同调度：
   - [`rust-cli.yml`](../.github/workflows/rust-cli.yml)：Linux `x86_64` & `aarch64` 的 `with-ocr` / `no-ocr` tarball（`GLIBC_<=2.28` 验证 + CLI/notify 契约测试）
   - [`windows-desktop-rust.yml`](../.github/workflows/windows-desktop-rust.yml)：Windows x64 安装包、Portable ZIP、`--self-test`、受限安装/卸载及从 `v2.4.1` 原地升级回归
   - [`macos-desktop-rust.yml`](../.github/workflows/macos-desktop-rust.yml)：macOS 15 `arm64` & `x86_64` 原生 `.app` + CLI 打包及 Keychain/OCR 离线检查
   - [`android-feasibility.yml`](../.github/workflows/android-feasibility.yml)：Android UniFFI 双 ABI 16 KB 对齐编译与 API 24/35(4K/16K) 模拟器验收（产出测试用 `.feasibility` debug 包，不对外发布）
3. **统一暂存（`stage-assets`）**：运行 [`stage_rust_assets.py`](../scripts/release/stage_rust_assets.py)（含 `--notes docs/releases/v<version>.md`），校验全部分发包的内部版本、来源 commit、ORT/OCR 清单、Slint 与第三方许可原文哈希、`GLIBC` 门禁，拒绝 `dirty` 源码后，将 **29 个文件**（10 个平台归档 + 相应元信息/许可清单 + `ASSET-MANIFEST.json` + `RELEASE-NOTES.md` + 统一 `SHA256SUMS.txt`）上传为 `release-staged-<SHA>`。
4. **草稿创建与持久 Android 签名并入（`release-publish`）**：
   - tag 触发时自动下载暂存包、复核 SHA256 与清单数量后创建 GitHub **Draft Release**（`prerelease` 除外）。
   - 维护者在干净的对应 tag commit（`main` HEAD）本地运行 `scripts/android/build-signed-preview.ps1`，以受限离机持久 RSA-4096 PKCS12 证书签出 `SWUCheckin-<android_version>-android.apk` 并通过 `verify_signed_apk.py`。
   - 将持久签名 APK、公开证书、验证报告、构建元数据与许可清单共 5 个 Android 文件追加到 Draft Release，并更新同步排序后的 `SHA256SUMS.txt`（共 **34 个资产**），全部核对无误后取消 Draft 并设为 **Latest Release**。

## 6. Windows Rust Desktop 构建与验收

[`windows-desktop-rust.yml`](../.github/workflows/windows-desktop-rust.yml) 构建在 `windows-2022`（`x86_64-pc-windows-msvc`）上执行：

- 使用 [`scripts/windows/build-rust.ps1`](../scripts/windows/build-rust.ps1) 编译 Slint `1.16.1` + Rust 核心，结合固定 SHA-256 的 `onnxruntime.dll`（`1.23.2`）与 `common_old.onnx` / `charset.json`（`ddddocr 1.6.1`）及 Inno Setup `6.7.3`（`swu-checkin-rust.iss`）生成 Setup 与 Portable ZIP（约 20 MiB）。
- `verify-install.ps1` 与 `verify-rust-upgrade.ps1` 验证 `--self-test`、无害 `SWUCheckin-CI-*` COM 任务、受限权限安装/Slint 启动/关闭/卸载、`--scheduled` 无控制台黑框及从 Python `v2.4.1` 升级时对 `%LOCALAPPDATA%\SWUCheckin` 凭据目录的完整保留。
- 仍无 Authenticode 签名（`"signature": "unsigned"`），严禁提示用户禁用 SmartScreen；完整验收要求见 [桌面版指南](windows-desktop.md)。

## 7. 修改与验证记录

PR 描述应区分“已通过”“平台跳过”“因环境无法运行”和“未执行”，并记录 commit 与工作流 run。不要硬编码测试数量或把历史构建的绿色结果当成本次 revision 的验证。

文档改动至少检查仓库内相对链接、命令与当前参数、稳定 tag/`main` 的差异、只读/正式模式说明以及敏感示例。跨平台安装、任务注册、卸载、权限或发布流程改动应执行对应平台验证，并保留安全失败路径测试；不要只测成功路径。

## 8. Android 手动客户端验证（UniFFI）

自 **2.0.0 / versionCode=11**（当前已升级至 **`2.0.1 / versionCode=12`**）起，Android 客户端（包名保持 `io.github.maximorabyte.swucheckin`）由原 Chaquopy + Python 3.13 全面切换至 **Rust `crates/swu-android-ffi` + UniFFI 原生绑定**：

- 保留既有 Jetpack Compose 单账号界面、人工图形验证码、`SecureAccountStore`（AndroidKeyStore AES-256-GCM）、查询/只读诊断和确认后的单次签到，**不提供 OCR、GPS 采集或后台自动签到**。
- 双 ABI（`arm64-v8a` / `x86_64`）编译均强制携带 `-Wl,-z,max-page-size=16384`，确保 16 KB 页大小设备兼容，并彻底移除 CPython/Chaquopy。
- [`android-feasibility.yml`](../.github/workflows/android-feasibility.yml) 在 API 24 (4 KB)、API 35 (4 KB) 与 API 35 (16 KB) 模拟器执行 debug `.feasibility` 构建与仪器测试；正式发布包由维护者本机 [`scripts/android/build-signed-preview.ps1`](../scripts/android/build-signed-preview.ps1) 生成并通过 `verify_signed_apk.py` 校验包名、`versionName=2.0.1`、`versionCode=12`、非 debuggable、持久证书指纹（`77ad72b4...`）、全部第三方许可与 16 KB ELF/ZIP 对齐。详情见 [Android 指南](android-client.md)。

## 9. macOS Rust 桌面预览验证

[macOS 指南](macos-desktop.md) 说明原生 arm64/x86_64 Slint `1.16.1` CI、Keychain 合成测试、`--self-test` / OCR 检查与未公证预览限制。[`macos-desktop-rust.yml`](../.github/workflows/macos-desktop-rust.yml) 分别在 `macos-15` (`arm64`) 与 `macos-15-intel` (`x86_64`) 运行 `scripts/macos/build-rust.sh`，产出带独立 `SHA256SUMS.txt` 与许可清单的 `SWUCheckin-3.0.1-macos15-<arch>-preview.zip` 及同架构独立 Rust CLI，保留 ad-hoc 签名并注明 `"notarized": false`。
