# SWU Checkin Rust 重构实施计划（Codex 可执行版）

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` (recommended) or `superpowers:executing-plans` to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking. **严禁跳过 Hard Gate（硬门禁）直接进入后续阶段。**

**Goal:** 将 `swu-checkin` 重构为单个 Cargo Workspace、一套共享 Rust 业务核心与多平台原生入口（Linux/Actions CLI、Windows/macOS 桌面端、Android 保留现有 Kotlin/Compose 壳 + Rust UniFFI 核心），在 100% 保持现有安全边界、文件格式和升级兼容的前提下，消除 Python/Chaquopy/PyInstaller 运行时依赖并大幅缩减发行包体积。

**Architecture:** 在仓库根目录建立 Cargo Workspace（`crates/swu-core`, `crates/swu-platform`, `crates/swu-ocr`, `crates/swu-notify`, `crates/swu-cli`, `crates/swu-desktop`, `crates/swu-android-ffi`），迁移期间完整保留现有 `src/swu_checkin` 和 `tests/` 作为差分对照基线。桌面与服务器 OCR 通过 `swu-ocr` 隔离并按需懒加载官方 ONNX Runtime 动态库（拒绝纯 Rust `tract`）；Windows/macOS 桌面端在通过 Slint 最小样机门禁后使用 Slint（`LicenseRef-Slint-Royalty-free-2.0`）；Android 保留现有 954 行 Kotlin/Jetpack Compose/Material 3 UI 与 `SecureAccountStore`，仅将 Chaquopy/CPython 替换为 UniFFI 编译的 Rust `.so`。

**Tech Stack:** Rust (stable MSRV >= 1.89, edition 2024), `reqwest` (`blocking`, `rustls-tls`, `cookies`), `scraper` (HTML5), `serde`/`serde_json`, `clap` (derive), `chrono` + `chrono-tz` (`Asia/Shanghai`), `sha2`, `ort` (`load-dynamic`, ONNX Runtime C API), `image`, `windows` (Win32 DPAPI / Task Scheduler COM / `LockFileEx`), `security-framework-sys`/`core-foundation-sys` (macOS Keychain), `lettre` (`rustls`), `slint` (`LicenseRef-Slint-Royalty-free-2.0`, 仅桌面端), `uniffi` + `cargo-ndk` (Android), `cargo-deny` + `cargo-about` (许可审计)。

**Spec & Contract References:**
- CLI 契约与退出码：`docs/cli-reference.md`
- 安全模型与脱敏边界：`docs/security.md`
- Linux systemd 与通知隔离：`DEPLOYMENT.md`、`deploy/systemd/*.service`
- GitHub Actions 契约：`GITHUB_ACTIONS.md`、`.github/workflows/checkin.yml`
- Windows 桌面与计划任务：`docs/windows-desktop.md`、`src/swu_checkin/desktop_backend.py`、`src/swu_checkin/desktop_errors.py`
- macOS 预览与 Keychain：`docs/macos-desktop.md`、`src/swu_checkin/macos_keychain.py`、`src/swu_checkin/macos_backend.py`
- Android 现有行为与验收：`docs/android-client.md`、`android/app/src/main/java/io/github/maximorabyte/swucheckin/`、`android/app/src/main/python/android_client.py`
- 许可条款：`LICENSE`（`MatchAll 非商业源码共享许可 1.0`）

---

## Global Constraints

每项任务必须隐式遵守以下硬约束，违反任一条即验收失败：

1. **许可合规（硬红线）**：本项目采用 `MatchAll 非商业源码共享许可 1.0`（禁止商用），**严禁以 GPLv3 方式引入 Slint**；桌面端使用 Slint 必须采用 `LicenseRef-Slint-Royalty-free-2.0`，在应用“关于”弹窗内展示 `AboutSlint` 组件（并在 README/Release 页保留署名），且纳入 `LICENSE-INVENTORY.json`。
2. **禁止引入常驻服务与重依赖**：不启动本地 HTTP 服务、不引入数据库、不引入插件系统、不使用 `tract` 作为默认 OCR 引擎、Android 产物绝不包含 OCR 模型与 ONNX Runtime。
3. **绝对脱敏与 Fail-Closed**：日志、stderr、UI 文案和全局 `panic` hook **绝不能**输出密码、token、ticket、OAuth state/code、完整回调 URL、宿舍楼栋/房间/坐标、原始服务端响应正文或未知业务码原值。解析不明确时一律 fail-closed，不做猜测式兼容。
4. **核心业务不变量**：
   - `status` 与 `--help` 不访问网络、不获取运行锁、不加载 OCR 动态库。
   - 正式运行锁在读取凭据前获取；锁被占用时 CLI 退出 `0`、stdout 为空、stderr 精确输出 `已有签到任务正在运行，本次跳过。`。
   - `SWUDK_PROBE_ONLY=1` 时，显式 `run` 拒绝执行并退出 `2`、stdout 为空；桌面正式签到拒绝执行并返回 `DesktopErrorCode::ReadonlyEnabled`。
   - 单次正式业务调用最多发出 **1 次** 签到提交 POST；无论提交抛出传输异常还是返回看似成功的响应，均须执行最多 **4 次** 只读回查（延迟 `0s / 0.3s / 0.6s / 1.0s`），仅服务端确认 `qdzt == "已签到"` 才返回 `CheckinStatus::Success (1)`，且提交后绝不触发外层重试。
   - `probe` 绝不提交签到、不获取正式锁、不写 `status.json`、不在业务读阶段因 cached session 401/403 恢复重登。
5. **Panic 策略与 FFI 边界**：Workspace 使用 `panic = "unwind"`（确保 `uniffi` 跨 FFI 边界可安全 `catch_unwind` 且不触发 UB），同时在所有二进制入口安装脱敏 panic hook，输出固定安全提示后以非零退出。
6. **兼容与可回滚**：配置、锁路径、状态文件（`status.json`、`desktop-config.json`、`desktop-last-run.json`、`coordinate-history.json`）、缓存（`auth-token-cache`）、凭据（`desktop-credentials.dpapi`、macOS Keychain `io.github.maximora-byte.swu-checkin.desktop-preview` / `desktop-credentials-v1`、Android `SecureAccountStore` AES-256-GCM + AAD）必须与 v2.4.1 / Android 1.1.4 保持字节级读写兼容。
7. **体积与性能验收预算**（每次发布同时记录压缩大小、解压大小、首屏时间、首次 OCR 耗时、峰值 RSS）：
   - 无 OCR CLI：`≤ 6 MiB`
   - Windows / Linux 含 OCR CLI：`≤ 25 MiB` / 架构
   - Windows / macOS 图形包：`≤ 35 MiB` / 架构
   - Android APK：`≤ 15 MiB` / ABI（同时单列 `arm64-v8a`、`x86_64` 与通用 APK，对照原 `41.5 MiB`）

---

## Review Focus

以下 5 类高危失效模式容易在重写时遗漏，已在对应任务中绑定专项测试：

1. **新旧进程跨语言运行锁互操作失败**：POSIX 上混用 `fcntl(F_SETLK)` 与 Python `fcntl.flock` 会导致互不排斥；Windows 上 Rust `LockFileEx` 与 Python `msvcrt.locking(fd, LK_NBLCK, 1)`（含空文件补写 `\0`）若共享模式或字节范围不一致会失效 → 绑定至 **Task 7** 跨语言实测。
2. **Windows 原地升级后计划任务断链或每晚闪黑框**：现有任务 `SWUCheckin-Desktop` 以 `InteractiveToken` 调用 `SWUCheckin.exe --scheduled`；若让任务直调 console 子系统 `swu-checkin.exe` 会每晚弹黑框且破坏老用户未重注册的任务 → 绑定至 **Task 15 & Task 16**。
3. **带噪/非 RGB 验证码图片在 Rust 预处理下识别率滑坡**：干净字体图一致不代表带噪、扭曲、RGBA/Palette PNG 在 `image` resize 插值与 Pillow `LANCZOS` 下也一致 → 绑定至 **Task 8** 50 张带噪多色彩模式回归对比。
4. **未捕获 panic 或 `reqwest`/`serde` 错误串泄露凭据/URL/未知业务码**：Rust `Debug`/`Display` 错误链默认包含完整 URL（可能含 ticket/state）或 JSON 片段 → 绑定至 **Task 5、Task 6、Task 10** 敏感字正则断言测试。
5. **现有持久化文件的权限、符号链接与历史版本回滚破坏**：`coordinate-history.json`（v1/v2）、`auth-token-cache`（POSIX `0600` / Windows DPAPI `dwFlags=0x1`）、`status.json`（`0640` + `notify` `O_NOFOLLOW|O_NONBLOCK`）、Android `SecureAccountStore`（同包名同证书覆盖解密）任何字段/标志偏移都会导致升级失败或回滚不可用 → 绑定至 **Task 4、Task 7、Task 9、Task 14、Task 18**。

---

## Workspace & File Structure Map

迁移期间现有 Python 目录（`src/`, `tests/`, `pyproject.toml`, `uv.lock`）保持可运行，新增 Rust Workspace 位于仓库根目录：

```text
swu-checkin/
├── Cargo.toml                          # Workspace 根配置 + release 体积优化 profile
├── Cargo.lock                          # 锁定全部 Rust 依赖
├── deny.toml                           # cargo-deny 许可与漏洞策略
├── crates/
│   ├── swu-core/                       # 纯业务核心（无平台凭据、无 OCR 强依赖、无 UI）
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── status.rs               # CheckinStatus(0..6), VacationStatus, 固定中文文案
│   │       ├── models.rs               # CheckinResult schema v1 严格序列化/校验
│   │       ├── time_utils.rs           # Asia/Shanghai 时间工具
│   │       ├── des.rs                  # 1:1 移植 des.js UTF-16 魔改 DES
│   │       ├── auth.rs                 # AuthFailureReason, AuthError, 状态映射
│   │       ├── api_models.rs           # Fail-closed 响应模型（学生/宿舍/任务/请假）
│   │       ├── geocoding.rs            # 高德/Nominatim 兜底 + 校区围栏 + WGS84->GCJ02
│   │       ├── coordinate_history.rs   # coordinate-history.json v1/v2 读写与 Trait
│   │       ├── oauth_flow.rs           # CAS/OAuth 逐跳发现与 HTML5(scraper) 表单校验
│   │       ├── identity.rs             # 多身份（研究生优先）选择页处理
│   │       ├── login.rs                # CaptchaProvider Trait、ticket 变换、token 交换
│   │       ├── client.rs               # SwuClient (reqwest blocking + rustls, no-redirect)
│   │       └── service.rs              # CheckinService 编排、重试、1次提交+4次回查、诊断
│   ├── swu-platform/                   # 平台适配（按 target_os 条件编译）
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── paths.rs                # 默认状态/缓存/锁/应用目录解析
│   │       ├── lock.rs                 # POSIX flock / Windows byte-0 LockFileEx + anti-TOCTOU
│   │       ├── storage.rs              # status.json 原子写入(0640)与严格读取
│   │       ├── token_store.rs          # FileTokenStore (POSIX 0600 / Win DPAPI 0x1)
│   │       ├── dpapi.rs                # #[cfg(windows)] CryptProtectData / CryptUnprotectData
│   │       ├── keychain.rs             # #[cfg(target_os="macos")] Security.framework FFI
│   │       └── linux_creds.rs          # #[cfg(unix)] /etc/swu-checkin/credentials.env 原子写入
│   ├── swu-ocr/                        # 本地 OCR（独立隔离 ONNX Runtime 依赖）
│   │   └── src/
│   │       ├── lib.rs                  # OcrEngine (OnceLock 懒加载, ort load-dynamic)
│   │       ├── preprocess.rs           # Pillow 等价灰度/缩放/归一化预处理
│   │       └── assets.rs               # 模型与字符表定位 + SHA256 校验
│   ├── swu-notify/                     # 独立通知引擎（绝不依赖 swu-ocr）
│   │   └── src/
│   │       ├── lib.rs                  # 状态读取(O_NOFOLLOW|O_NONBLOCK)、防重标记、子进程隔离
│   │       ├── telegram.rs             # Telegram Bot API HTTPS POST (no-redirect)
│   │       └── email.rs                # SMTP STARTTLS/SSL 发送
│   ├── swu-cli/                        # 命令行入口（feature = "ocr" 可裁剪）
│   │   └── src/
│   │       ├── main.rs                 # 参数解析、panic 脱敏、argv[0] swu-checkin-notify 兼容
│   │       ├── commands.rs             # setup/doctor/probe/run/status/notify/actions-result/admin
│   │       └── interactive.rs          # 账号/无回显密码读取
│   ├── swu-desktop-spike/              # [M1 Gate 临时验证 crate，通过后归档或升级]
│   ├── swu-desktop/                    # Windows & macOS 桌面端（Slint + Royalty-Free 2.0）
│   │   ├── ui/                         # .slint 声明式界面 + AboutSlint 署名弹窗
│   │   └── src/
│   │       ├── main.rs                 # Win GUI 子系统；--scheduled/--self-test 先于 Slint 短路
│   │       ├── errors.rs               # 封闭 DesktopErrorCode + 固定中文文案
│   │       ├── operations.rs           # 共享 DesktopOperations
│   │       ├── windows.rs              # DPAPI 凭据 + Task Scheduler COM/XML + --scheduled
│   │       └── macos.rs                # Keychain + MemoryTokenStore + Cmd+Q 保护
│   └── swu-android-ffi/                # Android UniFFI 动态库（绝不依赖 swu-ocr）
│       └── src/
│           ├── lib.rs                  # UniFFI 导出 AndroidCheckinClient / CaptchaBroker / probe
│           └── probe.rs                # 等价替换 android_probe.py
├── tests/contract/
│   └── golden/                         # 离线黄金用例 JSON（Python 与 Rust 共用）
├── scripts/
│   ├── contract/
│   │   ├── export_golden.py            # 从 Python 基线导出黄金测试向量
│   │   └── diff_cli.py                 # Python CLI vs Rust CLI 离线差分对比器
│   ├── linux/build-rust.sh             # 低 glibc 容器构建 x86_64/aarch64 CLI tarball
│   ├── windows/build-rust.ps1          # Rust Windows GUI+CLI+ORT 构建与打包
│   └── macos/build-rust.sh             # Rust macOS arm64/x86_64 .app + CLI 构建
└── packaging/rust/
    └── ort-manifest.json               # 各平台官方 ONNX Runtime C 库版本、URL、SHA256
```

---

## Phase 0：离线契约固化（黄金对照基线）

### Task 1: 提取离线契约黄金用例集与双实现 CLI 差分器

**Files:**
- Create: `scripts/contract/export_golden.py`
- Create: `scripts/contract/diff_cli.py`
- Create: `tests/contract/golden/des_vectors.json`
- Create: `tests/contract/golden/cli_cases.json`
- Create: `tests/contract/golden/api_models.json`
- Create: `tests/contract/golden/geocoding_vectors.json`
- Create: `tests/contract/golden/oauth_fixtures.json`
- Create: `tests/contract/golden/notify_cases.json`
- Test: `tests/test_contract_harness.py`

**Interfaces:**
- Consumes: 现有 `src/swu_checkin/*`（只读对照，不修改现有 Python 业务逻辑）
- Produces:
  - `tests/contract/golden/*.json`（所有后续 Rust crate 单测共享的黄金输入/期望输出）
  - `python scripts/contract/diff_cli.py --py-cmd <cmd> --rs-cmd <cmd>`（退出码 `0` 表示零差异）

- [ ] **Step 1: 编写黄金契约自检测试**
  - 在 `tests/test_contract_harness.py` 编写测试：
    - `test_des_golden_vectors_match_python`: 验证空串、1..17 字符、含中文/emoji 代理对边界、空 key 均与 `swu_checkin.des.des()` 逐字一致。
    - `test_cli_contract_cases_cover_critical_invariants`: 断言 `cli_cases.json` 必须包含：锁占用（exit `0`, stdout 空, stderr 精确文案）、锁路径相对路径（exit `1`）、`SWUDK_PROBE_ONLY=1` + 显式 `run`（exit `2`, stdout 空）、`SWUDK_PROBE_ONLY=1` + 无子命令（走 probe）、`run --probe` 冲突（exit `2`）、`status` 文件不存在（exit `0`）与损坏（exit `1`）、`checkin` 提交 POST 超时后回查确认成功（最多 1 次 POST + 最多 4 次回查，不重发提交）。
    - `test_diff_cli_self_comparison_passes`: 用 Python CLI 对比 Python CLI，`diff_cli.py` 返回 `0`。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `uv run --locked pytest tests/test_contract_harness.py -v`
  - Expected: FAIL (`FileNotFoundError` / missing golden fixtures and `diff_cli.py`)

- [ ] **Step 3: 实现 `scripts/contract/export_golden.py`、`scripts/contract/diff_cli.py` 并生成黄金 JSON**
  - `export_golden.py` 从现有 Python 模块导出脱敏黄金向量（绝不含真实账号/凭据/坐标），覆盖：
    - `des_vectors.json`: `[(username, password, random, expected_u, expected_p)]`
    - `api_models.json`: 学生、宿舍（含学校坐标、缺失坐标走地图、多定位项冲突 fail-closed）、任务（无任务/未签到/已签到/缺 id）、请假（分页、未同意、有效期内、畸形记录 fail-closed）、提交响应信号（`SUCCESS_CODES`、显式失败、结构异常）
    - `geocoding_vectors.json`: 楼栋查询归一化、北碚/荣昌围栏、`wgs84_to_gcj02` 误差 `< 1e-9`、Nominatim/Amap 单一匹配与歧义拒绝、`coordinate-history.json` v1/v2 解析
    - `oauth_fixtures.json`: 完整可信跳链 HTML、legacy HTTP `idm.swu.edu.cn/am/UI/Login` 升级、412 回调、404 landing、fragment ticket、研究生多身份选择页、不可信主机/端口/重复 query 拒绝用例
    - `cli_cases.json` 与 `notify_cases.json`: CLI 参数矩阵、schema v1 校验用例、状态文件、通知防重标记与过期/畸形状态模板。
  - `diff_cli.py` 启动本地 `http.server` 桩服务端（含固定场景路由与请求计数器，断言提交端点最多命中 1 次），在隔离临时目录执行同一组 CLI 用例，逐一比对两边的 `returncode`、JSON schema v1 字段（忽略 `duration_ms` 精确值仅校验 `>= 0`）、stdout/stderr 关键文案和写入的 `status.json` 结构。

- [ ] **Step 4: 运行测试并验证全部黄金用例通过**
  - Run: `uv run --locked python scripts/contract/export_golden.py && uv run --locked pytest tests/test_contract_harness.py -v`
  - Expected: PASS

- [ ] **Step 5: Commit**
  - `git add scripts/contract tests/contract tests/test_contract_harness.py`
  - `git commit -m "test(contract): add offline golden fixtures and CLI differential harness"`

---

## Phase 1：Cargo Workspace 骨架与核心业务库（`swu-core`）

### Task 2: 初始化 Cargo Workspace、发布优化配置与 `.gitignore`

**Files:**
- Create: `Cargo.toml`
- Create: `deny.toml`
- Create: `crates/swu-core/Cargo.toml`, `crates/swu-core/src/lib.rs`
- Create: `crates/swu-platform/Cargo.toml`, `crates/swu-platform/src/lib.rs`
- Create: `crates/swu-ocr/Cargo.toml`, `crates/swu-ocr/src/lib.rs`
- Create: `crates/swu-notify/Cargo.toml`, `crates/swu-notify/src/lib.rs`
- Create: `crates/swu-cli/Cargo.toml`, `crates/swu-cli/src/main.rs`
- Create: `crates/swu-desktop/Cargo.toml`, `crates/swu-desktop/src/main.rs`
- Create: `crates/swu-android-ffi/Cargo.toml`, `crates/swu-android-ffi/src/lib.rs`
- Modify: `.gitignore`（追加 `/target/` 与 `android/app/src/main/jniLibs/`）

**Interfaces:**
- Produces: 可正常 `cargo check --workspace` 与 `cargo test --workspace` 的最小 Workspace 骨架；`[workspace.package]` 统一 `version = "2.4.1"`、`edition = "2024"`、`rust-version = "1.89"`；`[profile.release]` 配置 `opt-level = "z"`, `lto = "thin"`, `codegen-units = 1`, `strip = true`, `panic = "unwind"`。

- [ ] **Step 1: 创建 Workspace 配置、空 crate 骨架与 `deny.toml`**
  - 在 `deny.toml` 明确禁止 `GPL-2.0`/`GPL-3.0`/`AGPL-3.0` 依赖（防止误按 GPLv3 引入 Slint 或其他 copyleft crate），允许 `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unicode-3.0`, `Zlib`, `BSL-1.0`, `CDLA-Permissive-2.0`, `LicenseRef-Slint-Royalty-free-2.0`（仅限桌面 crate）。
  - 更新 `.gitignore` 忽略 `/target/` 与 `android/app/src/main/jniLibs/`（确保不污染现有 `source_dirty` 发布检查）。

- [ ] **Step 2: 验证 Workspace 检查与现有 Python 测试均无回归**
  - Run: `cargo check --workspace && uv run --locked pytest -q`
  - Expected: `cargo check` 成功，Python 550 项测试保持全绿。

- [ ] **Step 3: Commit**
  - `git add .gitignore Cargo.toml Cargo.lock deny.toml crates/`
  - `git commit -m "chore(rust): scaffold Cargo workspace and license policy"`

---

### Task 3: 移植状态枚举、Schema v1 模型、上海时区与魔改 DES (`swu-core`)

**Files:**
- Create: `crates/swu-core/src/status.rs`
- Create: `crates/swu-core/src/models.rs`
- Create: `crates/swu-core/src/time_utils.rs`
- Create: `crates/swu-core/src/des.rs`
- Modify: `crates/swu-core/src/lib.rs`
- Test: `crates/swu-core/tests/golden_core_primitives.rs`

**Interfaces:**
- Consumes: `tests/contract/golden/des_vectors.json`
- Produces:
  - `pub enum VacationStatus { NoActiveLeave, ActiveLeave, Unknown }`
  - `pub enum CheckinStatus { NoTask = 0, Success = 1, AlreadyCheckedIn = 2, LoginFailed = 3, DataError = 4, OnLeave = 5, ProbePending = 6 }`
  - `impl CheckinStatus { pub fn code(self) -> u8; pub fn status_name(self) -> &'static str; pub fn message(self) -> &'static str; pub fn is_successful_checkin(self) -> bool; pub fn is_successful_probe(self) -> bool; }`
  - `pub enum RunMode { Checkin, Probe }`
  - `pub struct CheckinResult { pub schema_version: u8, pub mode: RunMode, pub status: &'static str, pub code: u8, pub message: &'static str, pub attempts: u32, pub duration_ms: u64 }`
  - `impl CheckinResult { pub fn from_status(status: CheckinStatus, attempts: u32, duration_ms: u64, mode: RunMode) -> Result<Self, SchemaError>; pub fn from_json_str(raw: &str) -> Result<Self, SchemaError>; pub fn to_json_compact(&self) -> String; }`
  - `pub fn now_shanghai() -> DateTime<FixedOffset>`, `pub fn today_shanghai() -> String`, `pub fn parse_swu_datetime(s: &str) -> Result<DateTime<FixedOffset>, TimeError>`, `pub fn epoch_milliseconds() -> i64`
  - `pub fn des_encrypt_pair(username: &str, password: &str, random: &str) -> (String, String)`

- [ ] **Step 1: 编写失败测试**
  - 在 `crates/swu-core/tests/golden_core_primitives.rs` 编写：
    - `des_matches_all_golden_vectors`: 读取 `des_vectors.json`，逐条断言 `des_encrypt_pair` 输出完全一致。
    - `checkin_result_enforces_schema_v1_strictly`: 断言 `checkin` 拒绝 `code=6`、`probe` 拒绝 `code=1`、多余字段/缺字段/布尔代替整数/`attempts=0`/错配 `message` 全部报错、正常序列化与 Python `to_json()` 键集合及值完全一致。
    - `shanghai_datetime_parsing_and_offset`: 断言偏移恒为 `+08:00`（28800s），不依赖宿主机 `TZ`。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p swu-core --test golden_core_primitives`
  - Expected: FAIL (compile error: symbols not defined)

- [ ] **Step 3: 实现 `status.rs`、`models.rs`、`time_utils.rs`、`des.rs`**
  - `des.rs` 必须按 `src/swu_checkin/des.py` 规则实现：将输入按 UTF-16 code units（`str::encode_utf16()`，注意不是 UTF-8 字节也不是 `char` 标量）每 4 个单元打包为大端 64 位块（不足补 0），按 `random` 每 4 个 UTF-16 单元切片逐层执行单块 DES 加密，输出大写十六进制。
  - `models.rs` 解析 JSON 时用 `serde_json::Value` 手动检查精确键集（7 个字段），禁止宽松反序列化（避免 `true` 被某些解析路径接受或静默忽略未知字段）。

- [ ] **Step 4: 运行测试确认通过**
  - Run: `cargo test -p swu-core --test golden_core_primitives`
  - Expected: PASS

- [ ] **Step 5: Commit**
  - `git add crates/swu-core`
  - `git commit -m "feat(core): port status, schema v1 models, time utils, and custom DES"`

---

### Task 4: 移植 Fail-Closed API 模型、地理编码兜底与坐标历史 (`swu-core`)

**Files:**
- Create: `crates/swu-core/src/api_models.rs`
- Create: `crates/swu-core/src/geocoding.rs`
- Create: `crates/swu-core/src/coordinate_history.rs`
- Modify: `crates/swu-core/src/lib.rs`
- Test: `crates/swu-core/tests/golden_api_and_geo.rs`

**Interfaces:**
- Consumes: Task 3 (`VacationStatus`, `parse_swu_datetime`, `now_shanghai`), `tests/contract/golden/api_models.json`, `tests/contract/golden/geocoding_vectors.json`
- Produces:
  - `pub struct StudentProfile { pub student_id: String }`
  - `pub struct DormitoryAddress { pub building: String, pub room: String }`
  - `pub struct DormitoryInfo { pub latitude: f64, pub longitude: f64, pub building: String, pub room: String }`
  - `impl DormitoryInfo { pub fn from_response(val: &Value) -> Result<Self, DormitorySchemaError>; pub fn extract_address_for_map_fallback(val: &Value) -> Option<DormitoryAddress>; }`
  - `pub struct Transition { pub record_id: Option<JsonId>, pub form_id: Option<JsonId>, pub checkin_status: String }` (`JsonId` 保留 `Str(String)` / `Int(i64)`，序列化时与服务端原类型一致)
  - `pub struct PendingTransition { pub record_id: JsonId, pub form_id: JsonId }`
  - `pub struct LeaveRecords { ... }` (`from_response`, `evaluate(now) -> VacationStatus`)
  - `pub struct Coordinates { pub latitude: f64, pub longitude: f64 }`
  - `pub fn wgs84_to_gcj02(lat: f64, lon: f64) -> Result<Coordinates, ApiSchemaError>`
  - `pub fn build_dormitory_queries(building: &str) -> (Vec<String>, CampusBounds, Vec<String>)`
  - `pub fn resolve_dormitory_coordinates(building: &str, timeout: Duration, amap_api_key: Option<&str>, base_urls: Option<GeocodeEndpoints>) -> Result<Coordinates, DormitorySchemaError>`
  - `pub trait CoordinateHistoryStore: Send + Sync { fn load_latest(&self, building: &str) -> Option<Coordinates>; fn record(&self, building: &str, coords: Coordinates, source: CoordinateSource) -> Result<(), HistoryError>; }`
  - `pub struct FileCoordinateHistoryStore`（兼容读取 `version: 1` 仅 `source=="school"` 与 `version: 2` 允许 `school`/`map`；写入 `version: 2`、最多 30 条、`sha256(building)`、POSIX `0600`、拒绝 symlink 与宽权限）

- [ ] **Step 1: 编写失败测试（含 Review Focus #5）**
  - 在 `crates/swu-core/tests/golden_api_and_geo.rs` 编写：
    - `api_models_match_golden_cases`: 验证全部正常/畸形/多定位项冲突/请假畸形 fail-closed 用例。
    - `geocoding_normalization_and_gcj02_match_golden`: 验证中文/阿拉伯楼栋归一化、北碚/荣昌围栏、WGS84→GCJ02 精度 `< 1e-9`、多匹配歧义拒绝。
    - `coordinate_history_v1_v2_roundtrip_and_security`: 验证读取 Python 生成的 v1/v2 文件、写入后 Python 可无损回读、POSIX 权限 `0644` 拒绝读取、symlink 拒绝读写。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p swu-core --test golden_api_and_geo`
  - Expected: FAIL

- [ ] **Step 3: 实现 `api_models.rs`、`geocoding.rs`、`coordinate_history.rs`**
  - 严格对齐 `src/swu_checkin/api_models.py`、`geocoding.py`、`coordinate_history.py` 的每一条校验：禁止 `bool` 被当作 `i64`/`f64`，`parse_coordinate` 校验 `is_finite()` 及范围，地图请求禁止重定向（`redirect::Policy::none()`），错误消息绝不回显楼栋名、房间号、坐标或 API Key。

- [ ] **Step 4: 运行测试确认通过**
  - Run: `cargo test -p swu-core --test golden_api_and_geo`
  - Expected: PASS

- [ ] **Step 5: Commit**
  - `git add crates/swu-core`
  - `git commit -m "feat(core): port fail-closed API models, geocoding fallback, and coordinate history"`

---

### Task 5: 移植 OAuth/CAS 发现、身份选择、登录流程与 `SwuClient` (`swu-core`)

**Files:**
- Create: `crates/swu-core/src/auth.rs`
- Create: `crates/swu-core/src/oauth_flow.rs`
- Create: `crates/swu-core/src/identity.rs`
- Create: `crates/swu-core/src/login.rs`
- Create: `crates/swu-core/src/client.rs`
- Modify: `crates/swu-core/src/lib.rs`
- Test: `crates/swu-core/tests/oauth_and_client.rs`

**Interfaces:**
- Consumes: Task 3 (`des_encrypt_pair`), Task 4 (`StudentProfile`, `DormitoryInfo`, `Transition`, `LeaveRecords`, `CoordinateHistoryStore`, `resolve_dormitory_coordinates`), `tests/contract/golden/oauth_fixtures.json`
- Produces:
  - `pub enum AuthFailureReason { CredentialRejected, CaptchaFailed, NetworkError, LoginPageChanged, OAuthFlowChanged, TicketFailed, TokenExchangeFailed, Unknown }`
  - `pub struct AuthError { pub reason: AuthFailureReason, ... }`（`Display` 仅返回 8 条固定脱敏中文常量）
  - `pub trait CaptchaProvider: Send + Sync { fn solve(&self, image_bytes: &[u8]) -> Result<Option<String>, CaptchaProviderError>; }`
  - `pub fn is_plausible_captcha(value: &str) -> bool`（`len >= 3 && bytes.all(is_ascii_alphanumeric)`）
  - `pub fn transform_ticket(ticket: &str) -> String`
  - `pub fn authenticate_token(username: &str, password: &str, timeout: Duration, captcha: &dyn CaptchaProvider, endpoints: &AuthEndpoints) -> Result<String, AuthError>`
  - `pub trait SwuApiClient: Send + Sync { fn get_student_profile(&self) -> Result<StudentProfile, ClientError>; fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError>; fn get_transition(&self) -> Result<Option<Transition>, ClientError>; fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError>; fn submit_checkin_form(&self, form_id: &JsonId, payload: &Value) -> Result<Value, ClientError>; }`
  - `pub struct HttpSwuClient`（基于 `reqwest::blocking::Client` + `rustls`，禁用自动重定向，HTTP 401/403 或响应顶层 `code` 为 `401`/`403` 映射为 `ClientError::SessionExpired`，请假分页 `pageSize=100` 上限 `20` 页且仅以空页证明完整）

- [ ] **Step 1: 编写失败测试（含 Review Focus #4 敏感信息零泄露测试）**
  - 在 `crates/swu-core/tests/oauth_and_client.rs` 编写：
    - `oauth_flow_matches_all_golden_fixtures`: 覆盖完整可信跳链、legacy HTTP IDM 升级、412/404 白名单、fragment ticket、研究生多身份优先选择、非白名单 host/port/重复 query 拒绝。
    - `captcha_download_enforces_1mib_and_no_redirect`: 验证 `> 1 MiB` 中止读取、3xx 拒绝、provider 返回 `None` 时终止不回退 OCR。
    - `client_maps_401_403_and_enforces_leave_completeness`: 验证 HTTP/业务码 401/403 → `SessionExpired`、短页继续翻页直到空页、超 20 页报 schema 错误、三层宿舍坐标兜底优先级（学校 → 地图 → 历史）。
    - `auth_and_client_errors_never_leak_secrets`: 构造含哨兵密码/token/ticket/楼栋名/未知业务码的失败响应，断言所有错误 `Display`/`Debug` 和诊断输出均不包含哨兵字符串。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p swu-core --test oauth_and_client`
  - Expected: FAIL

- [ ] **Step 3: 实现 `auth.rs`、`oauth_flow.rs`、`identity.rs`、`login.rs`、`client.rs`**
  - 使用 `scraper::Html::parse_document` 实现 HTML5 表单/input/img 解析，严格复刻 `src/swu_checkin/oauth_flow.py` 与 `identity.py` 的全部白名单集合（`TRUSTED_SWU_HOSTS`, `_ALLOWED_AUTH_PATHS`, `_REQUIRED_LOGIN_FIELDS`, `_PROGRAM_OWNED_FIELDS`）。
  - 为 `AuthEndpoints` 与 `ApiEndpoints` 提供默认生产 URL 常量及 `#[cfg(any(test, feature = "test-hooks"))]` 可覆盖构造，以便离线本地桩 HTTP 服务器测试。

- [ ] **Step 4: 运行测试确认通过**
  - Run: `cargo test -p swu-core --test oauth_and_client`
  - Expected: PASS

- [ ] **Step 5: Commit**
  - `git add crates/swu-core`
  - `git commit -m "feat(core): port OAuth/CAS discovery, login flow, and authenticated SWU client"`

---

### Task 6: 移植 `CheckinService` 编排、受限重试、1 次提交 + 4 次回查与脱敏诊断 (`swu-core`)

**Files:**
- Create: `crates/swu-core/src/service.rs`
- Modify: `crates/swu-core/src/lib.rs`
- Test: `crates/swu-core/tests/service_orchestration.rs`

**Interfaces:**
- Consumes: Task 3, Task 4, Task 5
- Produces:
  - `pub struct CachedToken { pub token: String, pub student_id: String }`
  - `pub trait TokenStore: Send + Sync { fn get(&self, username: &str) -> Result<Option<CachedToken>, TokenStoreError>; fn save(&self, username: &str, token: &str, student_id: &str) -> Result<(), TokenStoreError>; fn delete(&self, username: &str) -> Result<(), TokenStoreError>; }`
  - `pub struct MemoryTokenStore`
  - `pub struct DoctorReport { pub authentication: bool, pub leave_policy: bool, pub student_profile: bool, pub dormitory_schema: bool, pub checkin_api: bool }`
  - `pub fn business_response_succeeded(payload: &Value) -> bool`
  - `pub fn build_checkin_payload(submission: &CheckinSubmission, today: &str, epoch_ms: i64) -> Value`
  - `pub struct CheckinService<...>`（支持注入 `token_provider`, `client_factory`, `token_store`, `sleep`, `clock`, `retry_jitter`, `diagnostic`）
  - `impl CheckinService`:
    - `pub fn diagnose(&self, username: &str, password: &str, read_cache: bool, write_cache: bool) -> DoctorReport`
    - `pub fn run_probe(&self, username: &str, password: &str) -> CheckinResult`
    - `pub fn run_checkin(&self, username: &str, password: &str, max_attempts: u32, retry_delay_secs: u64) -> CheckinResult`

- [ ] **Step 1: 编写失败测试**
  - 在 `crates/swu-core/tests/service_orchestration.rs` 编写：
    - `submit_timeout_triggers_four_confirms_and_never_resubmits`: 提交返回超时后，确认回查间隔精确为 `[0, 300ms, 600ms, 1000ms]`，第 3 次确认 `已签到` 返回 `Success(1)`，且提交接口总调用次数严格为 `1`（即使 `max_attempts = 3`）。
    - `submit_business_ok_without_confirm_returns_data_error`: 提交返回 `{"code": 200}` 但 4 次回查均未见 `已签到`，返回 `DataError(4)` 且诊断为 `签到失败（stage=confirm，服务端状态未确认）`。
    - `cached_session_401_recovers_once_in_checkin_but_not_probe`: 正式 `checkin` 在请假/任务读阶段遇 cached session 401 清缓存并 fresh-auth 恢复一次；`probe` 遇同样场景不恢复直接失败。
    - `outer_retry_only_on_no_task_or_pre_submit_transient`: 凭据拒绝、验证码失败、schema 异常、提交后失败均 `attempts == 1`；无任务和提交前 503/超时按 `8s, 16s` 退避重试至 `max_attempts`。
    - `diagnostics_only_use_closed_categories`: 断言未知业务码（如 `"SECRET_123"`）只输出 `业务码已返回`，绝不出现在任何诊断行中。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p swu-core --test service_orchestration`
  - Expected: FAIL

- [ ] **Step 3: 实现 `service.rs`**
  - 逐行对照 `src/swu_checkin/service.py` 移植 stage 常量（`auth`, `token_validation`, `leave`, `transition`, `dormitory`, `submit`, `confirm`）、payload 字段（含 `qdsj: ["21:00", "23:30"]` 与固定 `qddz` 元数据字段）、以及 `business_response_succeeded`。

- [ ] **Step 4: 运行测试确认通过**
  - Run: `cargo test -p swu-core --test service_orchestration`
  - Expected: PASS

- [ ] **Step 5: Commit**
  - `git add crates/swu-core`
  - `git commit -m "feat(core): port CheckinService orchestration, retry policy, and 4x submit confirmation"`

---

## Phase 2：平台适配层与本地 OCR 隔离（`swu-platform` + `swu-ocr`）

### Task 7: 实现跨平台运行锁、状态存储、TokenStore 与系统凭据适配 (`swu-platform`)

**Files:**
- Create: `crates/swu-platform/src/paths.rs`
- Create: `crates/swu-platform/src/lock.rs`
- Create: `crates/swu-platform/src/storage.rs`
- Create: `crates/swu-platform/src/token_store.rs`
- Create: `crates/swu-platform/src/dpapi.rs` (`#[cfg(windows)]`)
- Create: `crates/swu-platform/src/keychain.rs` (`#[cfg(target_os = "macos")]`)
- Create: `crates/swu-platform/src/linux_creds.rs` (`#[cfg(unix)]`)
- Modify: `crates/swu-platform/src/lib.rs`
- Test: `crates/swu-platform/tests/lock_and_storage_interop.rs`

**Interfaces:**
- Consumes: `swu-core` (`CheckinStatus`, `TokenStore`, `CachedToken`, `now_shanghai`)
- Produces:
  - `pub fn default_lock_path() -> Result<PathBuf, RuntimeLockError>`（严格对齐 `SWUDK_LOCK_FILE` 绝对路径校验、Win `%LOCALAPPDATA%\SWUCheckin\checkin.lock`、POSIX `$XDG_RUNTIME_DIR/swu-checkin.lock` 或 `/tmp/swu-checkin-<uid>.lock`）
  - `pub struct RuntimeLock`（`acquire(path) -> Result<Option<Self>, RuntimeLockError>`, `Drop` 解锁并关闭句柄）
  - `pub struct StoredAttempt { pub at: String, pub code: u8, pub message: String }`
  - `pub struct StoredRunStatus { pub date: String, pub attempts: Vec<StoredAttempt>, pub successful: bool }`
  - `pub fn load_run_status(path: &Path) -> Result<Option<StoredRunStatus>, StatusStorageError>`
  - `pub fn record_run_status(path: &Path, status: CheckinStatus) -> Result<(), StatusStorageError>`
  - `pub struct FileTokenStore`（实现 `swu_core::TokenStore`）
  - `#[cfg(windows)] pub fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, PlatformError>` / `dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, PlatformError>`
  - `#[cfg(target_os = "macos")] pub struct MacOSKeychain`（`save`/`load`/`delete`，固定 `KeychainErrorCode`）
  - `#[cfg(unix)] pub fn write_linux_credentials_env(path: &Path, username: &str, password: &str) -> Result<(), PlatformError>`

- [ ] **Step 1: 编写失败测试（含 Review Focus #1 和 #5）**
  - 在 `crates/swu-platform/tests/lock_and_storage_interop.rs` 编写：
    - `lock_rejects_relative_path_and_symlinks`: 拒绝相对路径、symlink 与非普通文件。
    - `cross_language_lock_contention_with_python`: **子进程启动 `uv run --locked python -c` 持有 `swu_checkin.runtime_lock.RuntimeLock(path)` 时，Rust `RuntimeLock::acquire(path)` 返回 `Ok(None)`；反向由 Rust 持锁时，Python `RuntimeLock(path).acquire()` 返回 `False`；释放后双方均可重新获取**（同时在 Windows 与 Linux CI 上执行！）。
    - `status_json_bidirectional_compatibility`: Rust 写入的 `status.json` 可被 Python `load_run_status` 解析；Python 写入的可被 Rust 解析；POSIX 权限恒为 `0640`。
    - `#[cfg(windows)] dpapi_bidirectional_compatibility_with_python`: Python `WindowsDpapiProtector().protect()` 加密的密文可被 Rust `dpapi_unprotect` 解密，反之亦然（验证 `dwFlags = 0x1`、无 entropy/description 逐字节兼容）。
    - `token_store_rejects_broad_posix_perms_and_symlinks`: POSIX `0644` 或 symlink 的 `auth-token-cache` 必须拒绝读取。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p swu-platform --test lock_and_storage_interop`
  - Expected: FAIL

- [ ] **Step 3: 实现 `paths.rs`、`lock.rs`、`storage.rs`、`token_store.rs`、`dpapi.rs`、`keychain.rs`、`linux_creds.rs`**
  - `lock.rs` 关键实现细节：
    - POSIX：使用 `O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW` 打开，校验 `fstat` 为 regular file 且 `(st_dev, st_ino)` 与 `lstat` 一致，再调 `libc::flock(fd, LOCK_EX | LOCK_NB)`（**严禁使用 `fcntl(F_SETLK)`**）。
    - Windows：使用 `OpenOptions` + `FILE_SHARE_READ | FILE_SHARE_WRITE`（禁止 symlink via `GetFileAttributesW` reparse point 检查），若文件长度为 0 则写入 1 字节 `0u8`，再调 Win32 `LockFileEx(handle, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, &mut overlapped)`（与 `msvcrt.locking(..., LK_NBLCK, 1)` 锁同一 0 偏移 1 字节，保证双向互斥）。
  - `dpapi.rs`：`CryptProtectData`/`CryptUnprotectData` 传 `dwFlags = CRYPTPROTECT_UI_FORBIDDEN (0x1)`、`pOptionalEntropy = null`、`szDataDescr = null`，`finally` 调 `LocalFree`。
  - `keychain.rs`：严格复刻 `src/swu_checkin/macos_keychain.py` 的 `SecKeychainCopyDefault` + `SecItemAdd` / `SecItemUpdate`（遇 `errSecDuplicateItem` 只 update 不 delete-and-readd）+ `SecItemCopyMatching` + `SecItemDelete`，固定 service `io.github.maximora-byte.swu-checkin.desktop-preview`、account `desktop-credentials-v1`、payload JSON `{"schema_version":1,"username":...,"password":...}`、最大 65536 字节。

- [ ] **Step 4: 运行测试确认通过**
  - Run: `cargo test -p swu-platform --test lock_and_storage_interop`
  - Expected: PASS

- [ ] **Step 5: Commit**
  - `git add crates/swu-platform`
  - `git commit -m "feat(platform): implement cross-language locks, atomic storage, DPAPI, and Keychain bindings"`

---

### Task 8: 实现隔离的 `swu-ocr` Crate、带噪验证码对比验收与 ORT 供应链清单

**Files:**
- Create: `crates/swu-ocr/src/preprocess.rs`
- Create: `crates/swu-ocr/src/assets.rs`
- Create: `crates/swu-ocr/src/lib.rs`
- Create: `packaging/rust/ort-manifest.json`
- Create: `scripts/contract/eval_ocr_noisy.py`
- Test: `crates/swu-ocr/tests/ocr_parity.rs`

**Interfaces:**
- Consumes: `swu-core::CaptchaProvider`
- Produces:
  - `pub struct OcrConfig { pub ort_dylib_path: Option<PathBuf>, pub model_path: PathBuf, pub charset_path: PathBuf }`
  - `pub struct OcrEngine`（内部 `OnceLock` 延迟初始化，初始化前先设 `ORT_DISABLE_TELEMETRY=1`，实现 `swu_core::CaptchaProvider`）
  - `pub fn resolve_ocr_config() -> Result<OcrConfig, OcrError>`（优先级：`SWU_OCR_DIR` → 可执行文件同级 `ocr/` → macOS `../Resources/ocr/`）
  - `packaging/rust/ort-manifest.json`（锁定 `win-x64`, `linux-x64`, `linux-aarch64`, `osx-arm64`, `osx-x64` 五组官方 ONNX Runtime C 库版本、下载 URL、SHA256 与最低 OS/glibc 要求）

- [ ] **Step 1: 核实全平台 ORT C 库供应链并生成 `packaging/rust/ort-manifest.json`**
  - 核查官方 Microsoft ONNX Runtime Releases 中与所选 `ort` crate ABI 匹配的版本在 `win-x64`、`linux-x64`、`linux-aarch64`、`osx-arm64`、**特别是 `osx-x86_64`（Intel macOS）** 的预编译 C 库可用性。
  - 若最新 ORT 停发 `osx-x86_64` C 库，在此步显式锁定兼容 `osx-x86_64` 的 ORT 版本并在清单中记录各平台精确压缩体积与 SHA256（不允许隐式回退或未校验下载）。

- [ ] **Step 2: 编写带噪/多色彩模式 OCR 回归测试（Review Focus #3）**
  - 编写 `scripts/contract/eval_ocr_noisy.py`：从当前 Python 环境（`ddddocr`）导出临时模型/字符表目录（设置 `SWU_OCR_DIR`，**严禁将 `.onnx` 或动态库提交入 Git**），并生成 50 张合成验证码 PNG（覆盖 RGB/RGBA/Palette(P)/Grayscale(L)、干扰线、椒盐噪点、轻微旋转、不同宽高比），保存为临时测试集并记录 Python `ddddocr`（旧模型）输出。
  - 在 `crates/swu-ocr/tests/ocr_parity.rs` 编写：
    - `ocr_lazy_init_does_not_load_ort_until_classify`: 构造未触发推理时不加载动态库。
    - `ocr_matches_python_on_clean_and_noisy_captchas`: 当设置 `SWU_OCR_DIR` 时运行（CI 必设），对 24 张干净图要求 **100% 逐字一致**，对 50 张带噪/多色彩模式图要求 **`>= 98%` 逐字一致**（若有偏差，调整 `preprocess.rs` 缩放滤镜与灰度权重直到达标）。

- [ ] **Step 3: 运行测试确认失败**
  - Run: `cargo test -p swu-ocr --test ocr_parity`
  - Expected: FAIL

- [ ] **Step 4: 实现 `preprocess.rs`、`assets.rs`、`lib.rs`**
  - `preprocess.rs` 精确复刻 `ddddocr` 旧模型前处理：按 Pillow `L` 通道转灰度（ITU-R 601 `0.299R + 0.587G + 0.114B`，对 RGBA 先白底合成），按高度 `64` 等比缩放（`width = max(1, (orig_w * 64 / orig_h))`），像素归一化 `(v / 255.0 - 0.5) / 0.5`，输出 `[1, 1, 64, width]` `f32` tensor，CTC 贪心解码忽略 blank=0 与连续重复索引。
  - `lib.rs` 通过 `ort::init_from(dylib_path)` 显式加载同级 `onnxruntime` 动态库，设置 `intra_threads(1)` / 禁用 telemetry，限制单图像素 `<= 2_000_000` 与大小 `<= 1 MiB`。

- [ ] **Step 5: 运行测试确认通过**
  - Run: `cargo test -p swu-ocr --test ocr_parity`
  - Expected: PASS

- [ ] **Step 6: Commit**
  - `git add crates/swu-ocr packaging/rust/ort-manifest.json scripts/contract/eval_ocr_noisy.py`
  - `git commit -m "feat(ocr): implement lazy ONNX Runtime OCR crate and noisy captcha parity check"`

---

## Phase 3：通知隔离、独立 CLI、Linux 部署与 GitHub Actions（`swu-notify` + `swu-cli`）

### Task 9: 实现 `swu-notify` 独立通知引擎与进程隔离状态机

**Files:**
- Create: `crates/swu-notify/src/telegram.rs`
- Create: `crates/swu-notify/src/email.rs`
- Create: `crates/swu-notify/src/lib.rs`
- Test: `crates/swu-notify/tests/notify_isolation.rs`

**Interfaces:**
- Consumes: `swu-core` (`CheckinStatus`, `today_shanghai`), `swu-platform` (`StoredRunStatus`, `parse_run_status`), **严禁依赖 `swu-ocr`**
- Produces:
  - `pub fn run_notify_parent(self_exe: &Path) -> i32`（返回 `0`/`1`/`2`，逐字对齐 `src/swu_checkin/notify.py`）
  - `pub fn run_notify_send_child(channel: NotifyChannel) -> i32`（执行实际 Telegram/SMTP 发送）

- [ ] **Step 1: 编写失败测试（含 Review Focus #5）**
  - 在 `crates/swu-notify/tests/notify_isolation.rs` 编写：
    - `status_reader_rejects_fifo_symlink_and_oversized_file`: POSIX 下对 FIFO 不阻塞、拒绝 symlink 与 `> 16384` 字节状态文件，生成固定失败提醒模板。
    - `state_dir_rejects_overlap_and_imports_legacy_guards`: 私有目录重叠于共享目录时退出 `1`；首次运行导入旧 `notified-*`/`notify-attempt-*` 标记写入 `.legacy-guards-imported`。
    - `attempt_marker_prevents_replay_on_timeout_or_nonzero_exit`: 子进程超时或非零退出时强杀进程组、保留 `notify-attempt-YYYY-MM-DD`、二次调用直接退出 `1` 且不重新发送。
    - `dry_run_validates_without_markers_or_network`: `SWUDK_NOTIFY_DRY_RUN=1` 校验配置返回 `0`，不写标记不联网。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p swu-notify --test notify_isolation`
  - Expected: FAIL

- [ ] **Step 3: 实现 `telegram.rs`、`email.rs`、`lib.rs`**
  - `lib.rs`：`O_RDONLY | O_NOFOLLOW | O_NONBLOCK` 读 `status.json`；发送前 `O_WRONLY | O_CREAT | O_EXCL (0600)` 抢占 `notify-attempt-YYYY-MM-DD[-email]`；通过 `Command::new(self_exe).args(["notify", "--send-child", channel])` 派生独立会话子进程（POSIX `setsid()` + `stdin/stdout/stderr(Stdio::null())`），超时（默认 `120s`，允许 `30..=180s`）向整个 PGID 发送 `SIGTERM` + 等待 `2s` + `SIGKILL`；仅子进程退出 `0` 时写 `notified-YYYY-MM-DD[-email]`。
  - `telegram.rs`：`valid_bot_token` 正则 `^[0-9]+:[A-Za-z0-9_-]+$`，POST `https://api.telegram.org/bot<token>/sendMessage`（禁用重定向，响应上限 65536 字节，要求 `{"ok": true}`），异常绝不打印 token。
  - `email.rs`：支持 `SWUDK_SMTP_SECURITY=starttls|ssl`、端口 `1..=65535`、超时 `1..=60`、拒绝含 `\r`/`\n` 地址，失败仅输出 `email stage=send reason=smtp_error outcome=unknown_after_send`。

- [ ] **Step 4: 运行测试确认通过**
  - Run: `cargo test -p swu-notify --test notify_isolation`
  - Expected: PASS

- [ ] **Step 5: Commit**
  - `git add crates/swu-notify`
  - `git commit -m "feat(notify): implement isolated notifier with dedup markers and process-group timeout kill"`

---

### Task 10: 实现 `swu-cli` 全部子命令并通过 Python vs Rust 差分验收

**Files:**
- Create: `crates/swu-cli/src/interactive.rs`
- Create: `crates/swu-cli/src/commands.rs`
- Modify: `crates/swu-cli/src/main.rs`
- Modify: `crates/swu-cli/Cargo.toml`（`[features] default = ["ocr"]; ocr = ["dep:swu-ocr"]`）
- Test: `crates/swu-cli/tests/cli_contract.rs`

**Interfaces:**
- Consumes: `swu-core`, `swu-platform`, `swu-notify`, optional `swu-ocr`
- Produces: 可执行文件 `swu-checkin`（支持 `argv[0]` 软链名为 `swu-checkin-notify` 时自动进入 `notify` 模式），完整子命令：
  - `swu-checkin [--json] [--probe]`
  - `swu-checkin run [--json]`
  - `swu-checkin probe [--json]`
  - `swu-checkin setup`
  - `swu-checkin doctor`
  - `swu-checkin status [--file PATH]`
  - `swu-checkin notify [--send-child telegram|email]`
  - `swu-checkin actions-result <RESULT_JSON> <GITHUB_OUTPUT>`（严格等价 `python -m swu_checkin.actions_result`）
  - `swu-checkin admin set-credentials [--sync-notify]`（Unix root 等价 `deploy/swu-checkin-set-credentials.py`）
  - `swu-checkin --version`（输出 `swu-checkin <version>`）

- [ ] **Step 1: 编写失败测试（含 Review Focus #4 脱敏与零 OCR 加载检查）**
  - 在 `crates/swu-cli/tests/cli_contract.rs` 编写：
    - `cli_argument_conflicts_and_probe_only_exit_2`: 校验 `setup/doctor/status` 拒收 `--json`/`--probe`、`run --probe` 报错、`SWUDK_PROBE_ONLY=1` + `run` 退出 `2` 且 stdout 空。
    - `status_and_help_never_touch_ocr_or_network`: 设置无效 `SWU_OCR_DIR=/nonexistent`，`swu-checkin --help` 与 `swu-checkin status --file ...` 仍退出 `0`。
    - `actions_result_writes_exact_github_outputs`: 校验合法 schema v1 `checkin` 写入 4 行 `GITHUB_OUTPUT`；`mode=probe`、缺字段、布尔 code 退出 `2`。
    - `lock_busy_exits_0_with_empty_stdout_even_in_json_mode`: 持锁状态下运行 `swu-checkin run --json`，断言退出码 `0`、stdout 完全为空、stderr 包含 `已有签到任务正在运行，本次跳过。`。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p swu-cli --test cli_contract`
  - Expected: FAIL

- [ ] **Step 3: 实现 `interactive.rs`、`commands.rs`、`main.rs`**
  - 在 `main()` 最开始安装脱敏 `std::panic::set_hook`（仅向 stderr 输出固定 `未预期内部错误，已中止执行。`）。
  - JSON 模式下所有诊断输出重定向至 stderr，保证 stdout 只包含一个 schema v1 JSON 行。
  - `doctor` 精确输出 7 行固定标签（`Runtime`, `Credentials`, `SWU Authentication`, `Leave API`, `Student Profile`, `Dormitory Schema`, `Check-in API`）及 `✓`/`✗`。
  - 确保 `--no-default-features`（无 OCR 构建）编译通过，用于跟踪核心体积预算 `≤ 6 MiB`。

- [ ] **Step 4: 运行 Rust 单测 + Python/Rust 差分对比器**
  - Run:
    ```bash
    cargo test -p swu-cli
    cargo build --release -p swu-cli --no-default-features
    cargo build --release -p swu-cli
    uv run --locked python scripts/contract/diff_cli.py \
      --py-cmd "uv run --locked --no-dev swu-checkin" \
      --rs-cmd "target/release/swu-checkin"
    ```
  - Expected: 全部单测与差分对比 100% PASS；记录无 OCR CLI 压缩体积（目标 `≤ 6 MiB`）。

- [ ] **Step 5: Commit**
  - `git add crates/swu-cli`
  - `git commit -m "feat(cli): implement full Rust CLI parity with notify, actions-result, and admin commands"`

---

### Task 11: Linux 低 glibc 发行构建、systemd 兼容与 GitHub Actions 模板

**Files:**
- Create: `scripts/linux/build-rust.sh`
- Create: `deploy/systemd-rust/swu-checkin.service`
- Create: `deploy/systemd-rust/swu-checkin-probe.service`
- Create: `deploy/systemd-rust/swu-checkin-notify.service`
- Create: `.github/workflows/rust-cli.yml`
- Create: `.github/workflows/checkin-rust.yml`（灰度迁移期与现有 `checkin.yml` 并存，Phase 7 切换）
- Test: `tests/test_rust_linux_packaging.py`

**Interfaces:**
- Consumes: Task 8 (`packaging/rust/ort-manifest.json`), Task 10 (`swu-cli`)
- Produces:
  - `dist/linux/swu-checkin-<ver>-linux-x86_64.tar.gz` 与 `swu-checkin-<ver>-linux-aarch64.tar.gz`（内含 `bin/swu-checkin`, `bin/swu-checkin-notify -> swu-checkin`, `lib/libonnxruntime.so*`, `ocr/`, `deploy/systemd/*`, `BUILD-INFO.json`, `LICENSE-INVENTORY.json`, `SHA256SUMS.txt`）
  - 实测报告：`dist/linux/METRICS.json`（压缩大小、解压大小、冷启动时间、首次 OCR 耗时、峰值 RSS、最高 `GLIBC_*` 符号版本）

- [ ] **Step 1: 编写打包与 systemd/Actions 校验测试**
  - 在 `tests/test_rust_linux_packaging.py` 验证：
    - systemd unit 保持全部安全加固项（`NoNewPrivileges`, `ProtectSystem=strict`, `ProtectHome=true`, `DynamicUser=yes`, `KillMode=control-group`, `UMask=0077`）且不引用 `.venv` 或 Python。
    - `checkin-rust.yml` 下载指定版本/架构的 tarball 后先执行 `sha256sum -c` 再解压运行，保留 `fail-fast: false` 多账号 matrix、Secrets 映射、`swu-checkin actions-result` 严格校验与邮件通知分支。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `uv run --locked pytest tests/test_rust_linux_packaging.py -v`
  - Expected: FAIL

- [ ] **Step 3: 实现 `scripts/linux/build-rust.sh`、systemd units 与 workflows**
  - `build-rust.sh` 在低 glibc 基线容器（如 `manylinux_2_28` / Debian 11）或 `cargo-zigbuild --target x86_64-unknown-linux-gnu.2.28` 构建，构建后执行 `objdump -T` 断言最高 `GLIBC_` 版本不超过 ORT 要求基线；设置 `RPATH=$ORIGIN/../lib` 确保二进制自动定位同包内 `libonnxruntime.so`；执行离线自测与体积预算断言（无 OCR `≤ 6 MiB`，含 OCR `≤ 25 MiB`）。

- [ ] **Step 4: 在 Linux 环境/CI 验证打包、自测与测试通过**
  - Run: `uv run --locked pytest tests/test_rust_linux_packaging.py -v`（并在 Linux runner 执行 `./scripts/linux/build-rust.sh`）
  - Expected: PASS，压缩包 `≤ 25 MiB`，无 Python 依赖。

- [ ] **Step 5: Commit**
  - `git add scripts/linux deploy/systemd-rust .github/workflows/rust-cli.yml .github/workflows/checkin-rust.yml tests/test_rust_linux_packaging.py`
  - `git commit -m "build(linux): add low-glibc Rust CLI packaging, systemd units, and Actions workflow"`

---

## === HARD GATE 1（里程碑 M1：CLI 验收 + 桌面 Slint / Android UniFFI 最小原型门禁）===

> **执行规则**：在完成 Task 12 并满足全部门禁通过标准前，**禁止开始 Phase 4–6 的全量客户端开发**。若 Slint 在 Windows/macOS 实测中出现无法接受的中文输入法或无障碍缺陷，必须立即停下并在设计层切换桌面 UI 框架后再继续。

### Task 12: 桌面 Slint 三页最小样机 + Android UniFFI 最小原型

**Files:**
- Modify: `Cargo.toml`（临时加入 `crates/swu-desktop-spike` 成员）
- Create: `crates/swu-desktop-spike/Cargo.toml`
- Create: `crates/swu-desktop-spike/ui/spike.slint`
- Create: `crates/swu-desktop-spike/src/main.rs`
- Create: `crates/swu-android-ffi/src/spike.rs`（门禁通过后由 Task 13 升级为正式实现）
- Create: `docs/superpowers/reports/m1-gate-report.md`

**Interfaces:**
- Produces: M1 门禁实测报告 `docs/superpowers/reports/m1-gate-report.md`，记录：
  1. Linux/Windows CLI 无 OCR（`≤ 6 MiB`）与含 OCR（`≤ 25 MiB`）真实包体、启动耗时、首次 OCR 耗时、峰值内存。
  2. Windows + macOS Slint 三页样机（中文账号/密码输入、确认/验证码弹窗、结果页 + `AboutSlint`）实测结果：微软拼音/macOS 拼音 IME 预编辑与候选框跟随、中文字体无乱码、Tab/Enter/Esc 键盘导航、100%/150%/200% 缩放、Narrator/VoiceOver 读屏，以及估算打包大小。
  3. Android UniFFI 最小 `.so`（`arm64-v8a` + `x86_64`，链接器加 `-Wl,-z,max-page-size=16384`）在现有 Kotlin 壳中跑通 1 次合成登录+验证码回调的 APK 体积与 16 KB ELF LOAD 对齐检查结果。

- [ ] **Step 1: 构建桌面 Slint 三页样机（Windows + macOS）**
  - `spike.slint` 实现 3 个视图：中文账号密码输入（带密码遮罩与显隐切换）、弹窗（模拟验证码图片 + 确认复选框）、结果卡片 + `AboutSlint` 署名弹窗。
  - 在 Windows 10/11 与 macOS 15 上逐项人工+自动验收 IME、字体、键盘焦点、缩放与无障碍，记录结果到 `m1-gate-report.md`。

- [ ] **Step 2: 构建 Android UniFFI 最小 `.so` 并测量 APK 体积与 16 KB 对齐**
  - 用 `cargo-ndk -t arm64-v8a -t x86_64` 编译最小 `libswu_android_ffi.so`，检查 `readelf -l` 所有 `PT_LOAD` 段 `Align >= 0x4000 (16384)`，验证 Kotlin 侧可调通 Rust 函数与回调。

- [ ] **Step 3: 审核 M1 门禁结论并提交报告**
  - Run: `cargo check --workspace`
  - 确认 3 项门禁全部为 `PASS` 后记录结论至 `docs/superpowers/reports/m1-gate-report.md` 并 commit：
  - `git add crates/swu-desktop-spike docs/superpowers/reports/m1-gate-report.md`
  - `git commit -m "docs(m1): record CLI budgets, desktop Slint spike, and Android UniFFI gate results"`

---

## Phase 4：Android 客户端迁移（保留 Kotlin/Compose UI，移除 Chaquopy/Python）

### Task 13: 实现 `swu-android-ffi` 正式 UniFFI 桥接层

**Files:**
- Modify: `crates/swu-android-ffi/Cargo.toml`（`crate-type = ["cdylib", "rlib"]`，**绝不依赖 `swu-ocr`**）
- Create: `crates/swu-android-ffi/src/probe.rs`
- Modify: `crates/swu-android-ffi/src/lib.rs`
- Test: `crates/swu-android-ffi/tests/android_bridge_contract.rs`

**Interfaces:**
- Consumes: `swu-core` (`CheckinService`, `MemoryTokenStore`, `CaptchaProvider`), `swu-platform` (`RuntimeLock`)
- Produces（UniFFI 导出给 Kotlin，JSON 返回格式 100% 兼容现有 `CheckinController.kt` 与 `MainActivity.kt`）：
  - `#[uniffi::export(callback_interface)] pub trait CaptchaBroker: Send + Sync { fn is_cancelled(&self) -> bool; fn request(&self, image_bytes: Vec<u8>) -> Option<String>; }`
  - `#[derive(uniffi::Object)] pub struct AndroidCheckinClient`
    - `#[uniffi::constructor] pub fn new(broker: Box<dyn CaptchaBroker>, lock_path: String) -> Result<Arc<Self>, BridgeError>`
    - `pub fn run(&self, operation: String, username: String, password: String, confirmed: bool) -> String`
    - `pub fn clear(&self)`
  - `#[uniffi::export] pub fn run_environment_probe(private_dir: String, with_https: bool) -> String`
  - Debug-only (`#[cfg(feature = "synthetic-test")]`, **release 构建严禁开启**): 注入本地合成传输用于设备 instrumentation 测试。

- [ ] **Step 1: 编写失败测试**
  - 在 `crates/swu-android-ffi/tests/android_bridge_contract.rs` 编写：
    - `checkin_requires_explicit_confirmation`: `confirmed=false` 返回 `{"schema_version":1,"error":"confirmation_required"}` 且零网络请求。
    - `credential_change_clears_memory_tokens`: 修改用户名或密码后指纹变化，自动清空旧内存 token。
    - `cancel_blocks_unsent_submit_and_returns_cancelled`: `broker.is_cancelled() == true` 时在提交闸门拦截，返回 `{"schema_version":1,"error":"cancelled"}` 且提交调用次数为 `0`。
    - `lock_contention_returns_busy`: 另一线程/进程持锁时返回 `{"schema_version":1,"error":"busy"}`。
    - `environment_probe_reports_all_checks_without_ocr`: 验证 `core_ready`, `ocr_not_loaded`, `timezone`, `private_storage`, `formal_lock_contention`, `formal_lock_released`, `tls_verification`, `passed` 全为 `true`。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p swu-android-ffi --features synthetic-test`
  - Expected: FAIL

- [ ] **Step 3: 实现 `lib.rs` 与 `probe.rs`**
  - 逐项复刻 `android/app/src/main/python/android_client.py` 与 `android_probe.py` 的行为边界：凭据长度校验（`username <= 128`, `password <= 1024`）、随机 32 字节盐 + `sha256` 凭据指纹、受保护提交闸门、`diagnose` 允许读写进程内 `MemoryTokenStore`、`checkin` 固定 `max_attempts = 1`、任意内部错误只返回固定 error code，绝不泄露异常原文。

- [ ] **Step 4: 运行宿主机单测确认通过**
  - Run: `cargo test -p swu-android-ffi --features synthetic-test`
  - Expected: PASS

- [ ] **Step 5: Commit**
  - `git add crates/swu-android-ffi`
  - `git commit -m "feat(android): implement UniFFI Rust core bridge and environment probe"`

---

### Task 14: 接入现有 Android Kotlin/Compose 工程、剥离 Chaquopy 并全量验收

**Files:**
- Modify: `android/build.gradle.kts`（移除 `com.chaquo.python` 插件依赖）
- Modify: `android/app/build.gradle.kts`（移除 `chaquopy {}` 块、添加 JNA/UniFFI 依赖、开启 release R8 minify 与 ProGuard 规则、保留 `applicationId`/`minSdk=24`/`targetSdk=36`/`arm64-v8a`+`x86_64`/持久签名配置）
- Create: `android/app/proguard-rules.pro`（保留 UniFFI/JNA 符号）
- Create: `scripts/android/build-rust-jni.ps1` 与 `scripts/android/build-rust-jni.sh`（使用 `cargo-ndk` + `RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"` 生成双 ABI `.so` 与 Kotlin UniFFI bindings）
- Modify: `android/app/src/main/java/io/github/maximorabyte/swucheckin/CheckinController.kt`（将 `PythonRuntime` 切换为 `AndroidCheckinClient`）
- Modify: `android/app/src/main/java/io/github/maximorabyte/swucheckin/ProbeRunner.kt` & `MainActivity.kt`（调用 `runEnvironmentProbe`，适配 `core_ready` 字段）
- Delete: `android/app/src/main/java/io/github/maximorabyte/swucheckin/PythonRuntime.kt`, `android/app/src/main/python/`, `android/app/src/debug/python/`, `android/requirements-android.txt`
- Modify: `android/app/src/debug/java/io/github/maximorabyte/swucheckin/LockProbeService.kt`（跨进程锁探针改调 Rust `swu-platform::RuntimeLock` FFI，保持 debug-only）
- Modify: `android/app/src/androidTest/`（更新 `RuntimeFeasibilityTest.kt` 将 `python_313`/`core_import` 改为 `core_ready`，并更新合成客户端测试钩子，**保持全部 29–30 项业务/安全/日期/跨进程锁/覆盖升级断言不减少**）
- Modify: `android/app/src/main/assets/licenses/`（移除 CPython/Chaquopy 许可，补齐 Rust crate 许可清单）
- Keep Unchanged: `CheckinActivity.kt`, `SwuUi.kt`, `SwuTheme.kt`, `SecureAccountStore.kt`, `ManualCaptchaBroker.kt`

**Interfaces:**
- Consumes: Task 13 (`swu-android-ffi`)
- Produces: 无 Python、支持 16 KB 页对齐的 `arm64-v8a` / `x86_64` 单架构 APK（各 `≤ 15 MiB`）与通用 APK（远低于原 `41.5 MiB`），且与旧版 `1.1.4` 同包名同证书无缝覆盖升级。

- [ ] **Step 1: 构建双 ABI `.so` 与 Kotlin UniFFI 绑定**
  - Run: `./scripts/android/build-rust-jni.ps1 -Profile release`（debug 测试构建启用 `synthetic-test`，release 构建严禁启用）。
  - 校验生成的 `arm64-v8a/libswu_android_ffi.so` 与 `x86_64/libswu_android_ffi.so` 不含 `onnxruntime` 动态依赖，且所有 ELF `PT_LOAD` 满足 16 KB 对齐。

- [ ] **Step 2: 替换 `CheckinController.kt` / `ProbeRunner.kt` 并移除 Chaquopy**
  - 保持 `SecureAccountStore.kt`、`CheckinActivity.kt`、`SwuUi.kt`、`ManualCaptchaBroker.kt` 零改动，确保 `FLAG_SECURE`、AndroidKeyStore AES-256-GCM AAD、中文 IME、TalkBack 与界面交互 100% 连续。

- [ ] **Step 3: 运行全套 Android 模拟器 & 真机验收（含 Review Focus #5 旧版覆盖升级解密）**
  - Run:
    - 在官方 `API 24 / 4 KB`、`API 35 / 4 KB`、`API 35 / 16 KB` 模拟器运行全量 instrumentation 测试（首装 / 同版本覆盖 / 清数据）。
    - **跨架构大版本覆盖升级验证**：先安装旧 Python 版签名 `SWUCheckin-1.1.4-android.apk` 并保存合成账号 → 原地覆盖安装新 Rust 版签名 APK → 验证旧账号可成功解密读取、无崩溃、无清数据。
    - 运行 `scripts/android/verify_signed_apk.py` 校验签名指纹（`77ad72b44323fa7917470442e21fb258b5b8bc8a367e87c83ba6fa22d08f811a`）、非 debuggable、许可清单与 16 KB zipalign。
    - 记录单架构 APK（arm64 / x86_64）与通用 APK 体积及冷启动时间。

- [ ] **Step 4: Commit**
  - `git add android scripts/android`
  - `git commit -m "feat(android): replace Chaquopy/Python runtime with Rust UniFFI core"`

---

## Phase 5：Windows 图形客户端、计划任务兼容与打包（`swu-desktop`）

### Task 15: 实现 `swu-desktop` 共享后端与 Windows 原生适配（无窗口 `--scheduled` + Task Scheduler COM）

**Files:**
- Create: `crates/swu-desktop/src/errors.rs`
- Create: `crates/swu-desktop/src/operations.rs`
- Create: `crates/swu-desktop/src/windows.rs` (`#[cfg(windows)]`)
- Modify: `crates/swu-desktop/src/main.rs`
- Test: `crates/swu-desktop/tests/windows_backend.rs`

**Interfaces:**
- Consumes: `swu-core`, `swu-platform` (`RuntimeLock`, `FileTokenStore`, `dpapi_protect`/`unprotect`, `load_run_status`/`record_run_status`), `swu-ocr`
- Produces:
  - `pub enum DesktopErrorCode`（精确 28 个枚举值 + `ERROR_MESSAGES` 逐字对齐 `src/swu_checkin/desktop_errors.py`）
  - `pub struct DesktopOperations`（`diagnose`, `probe`, `check_in`, `status_text`）
  - `#[cfg(windows)] pub struct WindowsBackend`:
    - `save_credentials` / `load_credentials`（`%LOCALAPPDATA%\SWUCheckin\desktop-credentials.dpapi`，JSON `schema_version=1`，DPAPI `0x1`）
    - `task_exists(name)`（通过 Win32 COM `ITaskService::Connect` + `GetFolder("\\")` + `GetTask(name)`，仅 `HRESULT == 0x80070002 (ERROR_FILE_NOT_FOUND)` 判为不存在，其余访问拒绝/服务故障一律返回 `TaskQueryFailed`，绝不解析本地化文本！）
    - `build_task_xml(exe_path, sid, now)`（UTF-16 XML，含 XML 转义、`SWUCheckin-Desktop`、21:10/21:29/21:45 北京时间、`InteractiveToken`、`LeastPrivilege`、`IgnoreNew`、`PT15M`、`StartWhenAvailable=false`、`RunOnlyIfNetworkAvailable=true`、`Arguments=--scheduled`）
    - `set_schedule(enabled, mode)`（启用前拒绝旧 `SWUCheckin-Daily`、拒绝未保存凭据、先跑只读 `diagnose`、创建/删除后回查协调状态，不确定时返回 `TaskStateUncertain`）
    - `run_scheduled() -> i32`（读取 `desktop-config.json` + DPAPI 凭据、执行 `probe`/`check_in`、原子写 `desktop-last-run.json`）
    - `self_test() -> i32`（合成 TLS、时区、100x40 白图 OCR、DPAPI 往返、随机任务名明确不存在、临时 `RuntimeLock`）

- [ ] **Step 1: 编写失败测试（含 Review Focus #2）**
  - 在 `crates/swu-desktop/tests/windows_backend.rs` 编写：
    - `task_xml_escapes_paths_and_sets_exact_triggers`: 含 `&`/`<`/空格/中文路径正确 XML 转义；3 个触发器对应北京 21:10/21:29/21:45；`Arguments` 为 `--scheduled`。
    - `legacy_task_exists_blocks_enabling_schedule`: mock 检测到 `SWUCheckin-Daily` 返回 `DesktopErrorCode::LegacyTaskExists`。
    - `uncertain_task_delete_or_create_returns_task_state_uncertain`: 删除/创建命令状态与复查不一致时返回 `TaskStateUncertain`。
    - `scheduled_entrypoint_short_circuits_without_gui`: 验证 `SWUCheckin.exe --scheduled` 与 `--self-test` 在无桌面会话/不初始化 Slint 情况下执行并返回正确退出码。
    - `reads_python_generated_dpapi_and_config_files`: 验证可读取 Python v2.4.1 生成的 `desktop-credentials.dpapi`、`desktop-config.json`、`desktop-last-run.json`、`status.json`。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p swu-desktop --test windows_backend`
  - Expected: FAIL

- [ ] **Step 3: 实现 `errors.rs`、`operations.rs`、`windows.rs` 与 `main.rs` 入口分发**
  - `crates/swu-desktop/src/main.rs` 顶部使用 `#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]`，入口最先解析 `--scheduled` / `--self-test` / `--help`；命中 `--scheduled` 或 `--self-test` 时直接执行并 `std::process::exit(code)`，**绝不初始化 Slint**，确保老用户已有的 `SWUCheckin-Desktop` 任务原地升级无缝接管且零黑框闪现。

- [ ] **Step 4: 运行测试确认通过**
  - Run: `cargo test -p swu-desktop --test windows_backend`
  - Expected: PASS

- [ ] **Step 5: Commit**
  - `git add crates/swu-desktop`
  - `git commit -m "feat(desktop): implement shared desktop backend and Windows DPAPI/Task Scheduler adapter"`

---

### Task 16: 实现 Slint 桌面界面与 Windows 安装包/便携 ZIP 打包验收

**Files:**
- Create: `crates/swu-desktop/ui/app.slint`
- Create: `crates/swu-desktop/ui/components.slint`
- Create: `crates/swu-desktop/ui/about_slint.slint`（含强制 `AboutSlint` 署名组件）
- Create: `crates/swu-desktop/src/ui.rs`
- Create: `crates/swu-desktop/build.rs`（`slint_build::compile("ui/app.slint")` + Windows 图标/版本资源）
- Create: `scripts/windows/build-rust.ps1`
- Create: `packaging/windows/swu-checkin-rust.iss`（Inno Setup 非管理员安装到 `%LOCALAPPDATA%\Programs\SWUCheckin`，卸载仅删 `SWUCheckin-Desktop` 保留 `%LOCALAPPDATA%\SWUCheckin`）
- Create: `.github/workflows/windows-desktop-rust.yml`
- Test: `scripts/windows/verify-install.ps1` & `scripts/windows/verify-portable.ps1`（适配 Rust 产物目录）

**Interfaces:**
- Consumes: Task 15 (`DesktopOperations`, `WindowsBackend`), Task 10 (`swu-cli`), Task 8 (`swu-ocr`)
- Produces:
  - `dist/windows/SWUCheckin-<ver>-win-x64-Setup.exe`
  - `dist/windows/SWUCheckin-<ver>-win-x64-Portable.zip`（内含 `SWUCheckin.exe` GUI+`--scheduled`、`swu-checkin.exe` CLI、**唯一一份** `onnxruntime.dll` 与 `ocr/`、`BUILD-INFO.json`、`LICENSE-INVENTORY.json`、`SHA256SUMS.txt`）

- [ ] **Step 1: 实现 Slint 桌面界面与异步工作线程控制器**
  - 复刻并提升现有桌面安全交互：打开不联网、不触发提交；主线程永不阻塞（后台线程单任务互斥 `busy` 状态）；操作进行中拦截窗口关闭；手动签到与启用自动签到均弹出默认“否”的二次确认框；计划任务状态未知时锁定调度控件；“关于”弹窗包含 `AboutSlint` 组件满足 `LicenseRef-Slint-Royalty-free-2.0`。
  - 通过 `PlatformCapabilities` 结构体控制 Windows（显示定时任务卡、启动时后台读取本地配置）与 macOS（隐藏定时任务卡、显示显式读取/清除钥匙串按钮、启动时不碰钥匙串）差异。

- [ ] **Step 2: 编写并运行 Windows 打包脚本与隔离冒烟测试**
  - Run: `.\scripts\windows\build-rust.ps1`
  - 验证：
    1. `SWUCheckin.exe --self-test` 在隔离空 `LOCALAPPDATA` 且 `PATH` 无 Python 下退出 `0`。
    2. `swu-checkin.exe status` 与 `swu-checkin.exe --help` 退出 `0` 且共享同目录 `onnxruntime.dll` 与 `ocr/`。
    3. 压缩包 `SWUCheckin-<ver>-win-x64-Portable.zip` `≤ 35 MiB`（对照原 `162.3 MiB`）。
    4. 覆盖安装升级演练：在已安装 Python v2.4.1、存有 DPAPI 凭据并注册了 `SWUCheckin-Desktop` 的隔离环境下运行 Rust Setup 升级，验证旧 DPAPI 凭据可直接加载、旧计划任务 `SWUCheckin.exe --scheduled` 可正常无窗运行、无重复任务注册。

- [ ] **Step 3: Commit**
  - `git add crates/swu-desktop scripts/windows packaging/windows .github/workflows/windows-desktop-rust.yml`
  - `git commit -m "feat(windows): build Slint desktop app, shared CLI+ORT bundle, and upgrade smoke"`

---

## Phase 6：macOS 桌面客户端与双架构交付

### Task 17: 实现 macOS 后端（Keychain + 内存 TokenStore）与双架构 `.app`/CLI 打包

**Files:**
- Create: `crates/swu-desktop/src/macos.rs` (`#[cfg(target_os = "macos")]`)
- Modify: `crates/swu-desktop/src/main.rs` & `crates/swu-desktop/src/ui.rs`（接入 macOS 显式 Keychain 按钮、拒绝 `--scheduled`、`Cmd+Q`/Dock 退出忙态拦截）
- Create: `scripts/macos/build-rust.sh`
- Create: `.github/workflows/macos-desktop-rust.yml`
- Test: `crates/swu-desktop/tests/macos_backend.rs`

**Interfaces:**
- Consumes: `swu-platform::MacOSKeychain`, `swu-core::MemoryTokenStore`, `swu-ocr`, `swu-desktop::ui`
- Produces:
  - `dist/macos/SWUCheckin-<ver>-macos15-arm64-preview.zip`（`.app`，`≤ 35 MiB`）
  - `dist/macos/SWUCheckin-<ver>-macos15-x86_64-preview.zip`（`.app`，`≤ 35 MiB`）
  - `dist/macos/swu-checkin-<ver>-macos15-arm64.tar.gz` & `x86_64.tar.gz`（独立 CLI）

- [ ] **Step 1: 编写失败测试**
  - 在 `crates/swu-desktop/tests/macos_backend.rs` 编写：
    - `macos_never_touches_keychain_on_init_or_self_test`: 启动与 `--self-test` 对 Keychain 调用计数为 `0`。
    - `macos_rejects_scheduled_flag`: `--scheduled` 固定退出 `1` 且不读 Keychain、不联网。
    - `macos_tokens_stay_in_memory_and_clear_on_save_or_delete`: 绝不写入 POSIX 文件缓存；保存/删除账号时清空内存 token。
    - `macos_keychain_errors_map_to_closed_desktop_codes`: 取消/锁定/拒绝/损坏全部映射为固定 `DesktopErrorCode`，无系统原文泄露。

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p swu-desktop --test macos_backend`
  - Expected: FAIL

- [ ] **Step 3: 实现 `macos.rs`、`scripts/macos/build-rust.sh` 与双架构 CI**
  - `build-rust.sh` 分别在 `macos-15`（`arm64`）与 `macos-15-intel`（`x86_64`）原生构建 `.app` 和独立 CLI：
    - 将匹配架构的 `libonnxruntime.dylib` 放入 `Contents/Frameworks/` 并通过 `install_name_tool` 修正 `@executable_path/../Frameworks/libonnxruntime.dylib`；模型与 `LICENSE-INVENTORY.json`/`BUILD-INFO.json` 放入 `Contents/Resources/`（实体文件，不留悬空软链）。
    - 签名前冻结资源、执行 ad-hoc 签名并校验 `codesign --verify --deep --strict`、`lipo -archs` 架构唯一匹配、`--self-test` 通过、以及在一次性 macOS runner 上跑合成 Keychain 项增读改删冒烟测试。

- [ ] **Step 4: 在双架构 macOS CI 验证构建与自测通过**
  - Expected: `macos-15` (arm64) 与 `macos-15-intel` (x86_64) 均绿灯，压缩包均 `≤ 35 MiB/arch`。
  - 在发布说明中明确标注实机待验项：物理 Mac（双架构）全新用户首次打开、Gatekeeper 行为、从旧 Python `.app` 升级到 Rust `.app` 因 ad-hoc 签名变化触发的 Keychain 重新授权弹窗验证。

- [ ] **Step 5: Commit**
  - `git add crates/swu-desktop scripts/macos .github/workflows/macos-desktop-rust.yml`
  - `git commit -m "feat(macos): add macOS Keychain backend and dual-arch Rust .app/CLI builds"`

---

## Phase 7：合规审计、灰度升级/回滚验收与默认切换

### Task 18: 集成 Rust 许可审计、统一 Release 流水线与默认发行切换

**Files:**
- Modify: `Cargo.toml`（移除临时 `crates/swu-desktop-spike` 成员）
- Delete: `crates/swu-desktop-spike/`
- Modify: `packaging/license_inventory.py`（支持合并 `cargo-about` / `cargo-deny` 与 ORT/Slint 许可清单并逐文件校验 SHA256）
- Modify: `scripts/release/stage_assets.py` & `scripts/release/verify_artifacts.py`（纳入全部 Rust 发行物与 `METRICS.json` 体积预算检查）
- Modify: `.github/workflows/release.yml`（统一同源触发 Linux/Windows/macOS Rust 构建与校验）
- Modify: `.github/workflows/checkin.yml`（仅在预览版升级/回滚验收全通过后，切换为下载已校验 SHA256 的 Rust Linux CLI）
- Modify: `README.md`, `DEPLOYMENT.md`, `GITHUB_ACTIONS.md`, `docs/cli-reference.md`, `docs/windows-desktop.md`, `docs/macos-desktop.md`, `docs/android-client.md`（更新安装/升级/回滚说明，声明 Python 版与历史 Python API 的冻结/弃用窗口，在下载页保留 Slint 署名徽章）

**Interfaces:**
- Consumes: Phase 3–6 全部产物与审计报告
- Produces: 单一可验证同源 Release 资产集 + 完整升级与回滚验收记录

- [ ] **Step 1: 接入 `cargo-deny` + 许可/哈希清单自动校验**
  - Run: `cargo deny check licenses advisories bans`
  - 验证所有平台产物内 `LICENSE-INVENTORY.json` 明确包含：`MatchAll 非商业源码共享许可 1.0`、上游 MIT、ONNX Runtime MIT、Rust 依赖 crate 原文，以及桌面包中的 `LicenseRef-Slint-Royalty-free-2.0`。

- [ ] **Step 2: 执行全平台升级与回滚矩阵演练（发布 Preview 版本）**
  - **Linux**：从 Python `/opt/swu-checkin` symlink 切换至 Rust release 目录 → 验证 `status.json`、`auth-token-cache`、`coordinate-history.json`、`/var/lib/swu-checkin-notify` 防重标记兼容 → 回滚 symlink 至 Python 版并验证无损坏。
  - **Windows**：从 v2.4.1 Setup 原地升级至 Rust Setup → 验证旧 DPAPI 凭据与既有 `SWUCheckin-Desktop` 任务直接生效 → 卸载并回装 v2.4.1 验证配置兼容。
  - **macOS**：验证双架构 `.app` 离线自测、合成 Keychain 往返与独立 CLI。
  - **Android**：验证持久签名 APK 覆盖安装旧 v1.1.4 后 `SecureAccountStore` 账号可解密，且 60 项模拟器测试 + 真机验收通过。
  - **体积与性能总表**：核对全部发行物满足 Global Constraints 预算并附启动/OCR/内存实测数据。

- [ ] **Step 3: 切换默认发行物与文档，冻结旧 Python 发行线**
  - 将 `.github/workflows/checkin-rust.yml` 升级替换 `.github/workflows/checkin.yml`，移除临时 `crates/swu-desktop-spike`。
  - Run: `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo deny check && uv run --locked pytest -q`
  - Expected: 全部绿灯。

- [ ] **Step 4: Commit**
  - `git add .`
  - `git commit -m "chore(release): finalize Rust workspace cutover, license audit, and migration docs"`
