# Rust 跨平台验收清单

本清单用于 Phase B 切换前在各目标平台完成可复现、可审计的验收。命令按“先完全离线校验 → 再只读探测 → 最后仅授权灰度”的顺序组织。

> [!CAUTION]
> **严禁未经授权执行学校接口请求或正式打卡**：
> 1. 严禁使用他人账号，或在未经账号持有人本人明确授权的情况下执行 `doctor`、`probe`、`run`、桌面探测或手机端登录/提交；
> 2. 严禁将真实学号、校园网密码、`fighter-auth-token`、验证码、宿舍楼栋/房间/坐标写入 Git 仓库、PR、CI Secrets、Issue 或公开日志/截图；
> 3. 本工具沿用学校接口返回的寝室坐标，不测量真实 GPS，不能证明本人在寝；仅在本人确实在寝且符合学校规定时执行正式签到；
> 4. 任何“离线步骤”均不得联网，也不得读取或覆盖用户正在使用的生产凭据与计划任务。

---

## 1. Linux（`x86_64` / `aarch64` 与 systemd 互操作）

### 1.1 离线校验与二进制检查

从发布预检或发行页下载对应架构 tarball（`no-ocr` 或 `with-ocr`）与 `SHA256SUMS.txt` 后执行：

```bash
ARCH="$(uname -m)"   # x86_64 或 aarch64
VARIANT="no-ocr"     # 或 with-ocr
TARBALL="$(ls swu-checkin-*-linux-${ARCH}-${VARIANT}.tar.gz)"

# 1) 外层压缩包校验与解包
grep -E "^[0-9a-f]{64}  ${TARBALL}$" SHA256SUMS.txt | sha256sum -c -
STAGE="$(mktemp -d)"
tar -xzf "${TARBALL}" -C "${STAGE}"
(cd "${STAGE}" && sha256sum -c SHA256SUMS.txt)

# 2) 验证 GLIBC 上限 <= 2.28 及无契约测试钩子
readelf --version-info -W "${STAGE}/bin/swu-checkin" | grep -oE 'GLIBC_[0-9]+\.[0-9]+' | sort -Vu
! grep -aqE 'SWU_CONTRACT_URL|contract-offline-version' "${STAGE}/bin/swu-checkin"

# 3) 离线 CLI 检查（不联网、不写文件）
env -u SWUDK_USERNAME -u SWUDK_PASSWORD -u SWUDK_AUTH_TOKEN \
  SWU_OCR_DIR=/nonexistent/unused-ocr \
  "${STAGE}/bin/swu-checkin" --help >/dev/null
"${STAGE}/bin/swu-checkin" --version
"${STAGE}/bin/swu-checkin" status --file "${STAGE}/missing-status.json"
```

- [ ] 外层与包内 `SHA256SUMS.txt` 全部校验通过
- [ ] `BUILD-INFO.json` 与 `LICENSE-INVENTORY.json` 源码 commit 一致且无缺失许可
- [ ] `bin/swu-checkin` 最高符号版本 `≤ GLIBC_2.28`（`with-ocr` 时同时检查 `lib/libonnxruntime.so`）
- [ ] `--help`、`--version`、`status --file <不存在路径>` 均返回退出码 `0`

### 1.2 授权只读诊断与状态检查

> [!WARNING]
> 仅由账号持有人本人在受控主机执行；以下步骤会访问学校认证与只读查询接口，但**不会**调用签到提交接口。

```bash
# 交互或通过 0600 credentials.env 注入凭据后运行（不写入 token cache）
/opt/swu-checkin-rust/bin/swu-checkin doctor

# 只读探测 JSON（校验 schema_version=1 且 mode=="probe"）
/opt/swu-checkin-rust/bin/swu-checkin probe --json

# 只读查看当前生产状态文件（与 Python 共享格式）
sudo -u swu-checkin /opt/swu-checkin-rust/bin/swu-checkin status \
  --file /var/lib/swu-checkin/status.json
```

- [ ] `doctor` 7 项（`Runtime`, `Credentials`, `SWU Authentication`, `Leave API`, `Student Profile`, `Dormitory Schema`, `Check-in API`）全为 `✓` 且退出码 `0`
- [ ] `probe --json` 返回合法 `schema_version=1`、`mode="probe"`，退出码 `0`，且不修改 `/var/lib/swu-checkin/status.json`
- [ ] `status` 能无损读取既有 Python 写入的 `status.json`

### 1.3 systemd 互操作检查（`swu-checkin.service` / `swu-checkin-rust-notify.service`）

```bash
# 校验 Rust systemd units 语法与沙箱配置（deploy/systemd-rust/*.service, *.timer）
systemd-analyze verify /etc/systemd/system/swu-checkin*.service /etc/systemd/system/swu-checkin*.timer

# 验证通知器干跑（不联网、不写标记；仅校验配置与读取 /var/lib/swu-checkin/status.json 权限）
NOTIFY_SANDBOX="$(mktemp -d)"
chmod 0700 "${NOTIFY_SANDBOX}"
sudo -u swu-checkin-notify env \
  SWUDK_NOTIFY_DRY_RUN=1 \
  SWUDK_STATE_DIR=/var/lib/swu-checkin \
  SWUDK_NOTIFY_STATE_DIR="${NOTIFY_SANDBOX}" \
  SWUDK_NOTIFY_TARGET=dry-run-target \
  SWUDK_NOTIFY_CHANNEL=email \
  /opt/swu-checkin-rust/bin/swu-checkin-notify
rm -rf "${NOTIFY_SANDBOX}"

# 验证运行中 probe unit（不会提交签到）
sudo systemctl start swu-checkin-rust-probe.service
systemctl show swu-checkin-rust-probe.service -p Result -p ExecMainStatus
sudo journalctl -u swu-checkin-rust-probe.service -n 50 --no-pager
```

- [ ] `systemd-analyze verify` 无错误
- [ ] `swu-checkin.service` 与 `swu-checkin-rust-notify.service` 均可与既有 `/var/lib/swu-checkin/status.json`（`0640`）、`coordinate-history.json`（`0600`）、`auth-token-cache`（`0600`）与 `checkin.lock`（`flock` 互斥）正常协同
- [ ] 若演练了同日升级/回滚，确认 `/var/lib/swu-checkin-notify` 当日去重标记未被破坏
- [ ] 清理临时解包目录：`rm -rf "${STAGE}"`

---

## 2. Windows 10/11 x64（Portable ZIP 与 Setup 安装器）

### 2.1 离线脚本预检（隔离沙箱，不碰真实配置与任务）

在 Windows PowerShell 5.1 或 PowerShell 7 中运行仓库验收脚本（替换实际构建产物路径）：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows\verify-rust-upgrade.ps1 `
  -PortableZip .\dist\windows\SWUCheckin-2.4.1-win-x64-Portable.zip `
  -SetupExe .\dist\windows\SWUCheckin-2.4.1-win-x64-Setup.exe `
  -ExpectedVersion 2.4.1
```

该脚本自动在隔离临时目录完成以下检查并在退出时清理：
- [ ] 解压到含中文字符路径 `Extracted 中文路径\SWUCheckin\`
- [ ] 核对 `SWUCheckin.exe`、`swu-checkin.exe`、唯一一份 `onnxruntime.dll`、`ocr\common_old.onnx`、`ocr\charset.json`、`ocr\ocr-manifest.json`、`LICENSE`、`BUILD-INFO.json`、`LICENSE-INVENTORY.json`、`SHA256SUMS.txt`
- [ ] 逐文件核对 `SHA256SUMS.txt` 哈希
- [ ] `BUILD-INFO.json` 中 `ocr_bundled -eq $true` 且版本匹配
- [ ] `LICENSE-INVENTORY.json` 中 `missing.Count -eq 0` 且包含 `Microsoft.ML.OnnxRuntime` 与 `ddddocr`
- [ ] `SWUCheckin.exe` PE 文件信息 `CompanyName -eq 'MatchAll'`
- [ ] 在隔离 `LOCALAPPDATA`、系统最小 `PATH`、清除 `SWUDK_*`/`SWU_*` 环境变量下运行 `SWUCheckin.exe --self-test` 退出 `0` 且不写入任何用户文件
- [ ] `swu-checkin.exe --help`、`--version` 与 `status --file <不存在路径>` 均退出 `0`

### 2.2 干净标准用户覆盖升级、定时无黑框与卸载保留检查

在没有 Python / uv 的干净 Windows 10/11 x64 标准用户环境执行（**保持系统 Defender / SmartScreen 开启，不关闭安全防护**）：

1. **前置基线（升级演练）**：安装 Python `SWUCheckin-2.4.1-win-x64-Setup.exe`，打开窗口输入持有人账号（或仅使用隔离测试用户的合成配置演练安装器流程）并点击“保存账号”，如演练任务，仅先启用 `只读检测（probe）` 模式的 `SWUCheckin-Desktop` 任务，然后关闭所有窗口。
2. **原地覆盖升级**：
   - 双击运行 Rust 版 `SWUCheckin-<version>-win-x64-Setup.exe`（记录未签名包触发的 SmartScreen 提示现象，不推荐绕过），安装到默认 `%LOCALAPPDATA%\Programs\SWUCheckin`（不应请求 UAC 管理员提权）。
   - 从开始菜单打开 **SWU Checkin**：
     - [ ] 窗口正常启动、中文字符与微软拼音输入法预编辑/候选框正常、不自动联网或提交
     - [ ] 点击 **关于** 弹窗，确认显示 `MatchAll`、`LicenseRef-Slint-Royalty-free-2.0` 与 `AboutSlint` 组件
     - [ ] 原 v2.4.1 保存的 `desktop-credentials.dpapi` 自动解密恢复，且原有 `SWUCheckin-Desktop` 状态正确识别、未重复注册第二个任务
3. **验证 `--scheduled` 无控制台黑框闪现**：
   - 在已保存账号且任务设为 `probe` 只读模式（或使用只读 `probe` 配置）的前提下，手动触发计划任务或执行：
     ```powershell
     & "$env:LOCALAPPDATA\Programs\SWUCheckin\SWUCheckin.exe" --scheduled
     Write-Host "ExitCode=$LASTEXITCODE"
     ```
   - [ ] 运行期间**无黑色控制台窗口闪现**（`windows_subsystem = "windows"`），退出码为 `0`，并可在 `%LOCALAPPDATA%\SWUCheckin\desktop-last-run.json` 观察到只读结果更新（若未授权运行学校接口，跳过在线触发，仅确认任务 XML 指向 `SWUCheckin.exe --scheduled`）
4. **卸载保留用户数据检查**：
   - 通过 Windows“设置 → 应用”卸载 **SWU Checkin**（或直接运行 `%LOCALAPPDATA%\Programs\SWUCheckin\unins000.exe`）。
   - [ ] `%LOCALAPPDATA%\Programs\SWUCheckin`、`开始菜单\SWU Checkin.lnk`、卸载注册表项与 `SWUCheckin-Desktop` 任务均已删除
   - [ ] `%LOCALAPPDATA%\SWUCheckin\` 及其中的 `desktop-credentials.dpapi`、`auth-token-cache`、`status.json`、`coordinate-history.json` 被完整保留（若同时存在旧 `SWUCheckin-Daily` 任务或第三方任务，未被误删）

---

## 3. macOS 15（`arm64` 与 `x86_64` 原生双架构）

> [!NOTE]
> 请分别在原生 Apple Silicon（`arm64`）与原生 Intel（`x86_64`）实体机上以全新标准用户验证，不要用 Rosetta 转译替代架构验收。不得提供或使用 `xattr -cr` 等绕过 Gatekeeper 的命令。

### 3.1 离线校验与二进制验证

```bash
ARCH="$(uname -m)"   # arm64 或 x86_64
APP_ZIP="$(ls SWUCheckin-*-macos15-${ARCH}-preview.zip)"
CLI_TGZ="$(ls swu-checkin-*-macos15-${ARCH}.tar.gz)"

# 1) 校验与解包（必须使用 ditto 保留资源分支与符号链接语义）
shasum -a 256 -c SHA256SUMS.txt
STAGE="$(mktemp -d)"
ditto -x -k "${APP_ZIP}" "${STAGE}"
mkdir -p "${STAGE}/cli"
tar -xzf "${CLI_TGZ}" -C "${STAGE}/cli"

# 2) 验证原生架构与 ad-hoc 签名
lipo -archs "${STAGE}/SWUCheckin.app/Contents/MacOS/SWUCheckin"
lipo -archs "${STAGE}/SWUCheckin.app/Contents/Frameworks/libonnxruntime.dylib"
codesign --verify --deep --strict "${STAGE}/SWUCheckin.app"
codesign --display --verbose=4 "${STAGE}/SWUCheckin.app" 2>&1 | grep -F 'Signature=adhoc'

# 3) 离线自测（含 OCR 推理）、--scheduled 拒绝与独立 CLI 检查
"${STAGE}/SWUCheckin.app/Contents/MacOS/SWUCheckin" --self-test
set +e
"${STAGE}/SWUCheckin.app/Contents/MacOS/SWUCheckin" --scheduled
echo "scheduled_exit=$?"   # 必须为 1
set -e
"${STAGE}/cli/bin/swu-checkin" --help >/dev/null
"${STAGE}/cli/bin/swu-checkin" --version
"${STAGE}/cli/bin/swu-checkin" status --file "${STAGE}/missing-status.json"
```

- [ ] `lipo -archs` 输出与本机架构（`arm64` 或 `x86_64`）严格一致
- [ ] `codesign --verify --deep --strict` 通过，确认为 `ad-hoc` 签名
- [ ] `--self-test` 返回 `0`（不访问钥匙串、不连接学校、完成 OCR 模型加载与合成图推理）
- [ ] `--scheduled` 严格返回 `1`，`swu-checkin` 独立 CLI 离线命令均返回 `0`

### 3.2 实体 Mac 交互、Gatekeeper 与 Keychain 检查

- [ ] **Gatekeeper 检查**：从浏览器下载 ZIP 解压并按 Apple 官方引导打开 `.app`，记录实际 Gatekeeper 拦截/提示表现
- [ ] **启动静默边界**：首次打开窗口不联网、不读取钥匙串、界面显示 `SWU 查寝 <版本> · MatchAll` 与明确无定时任务说明
- [ ] **Keychain 存取与升级重授权**：
  - 点击“保存账号”并输入密码后，确认弹出系统默认文件型钥匙串授权；点击“读取已存账号”可恢复账号且拒绝对话框时显示固定安全错误提示
  - 若从旧 Python 预览版升级，验证因 ad-hoc 签名变更触发系统重新授权提示后的可用性（service `io.github.maximora-byte.swu-checkin.desktop-preview` / account `desktop-credentials-v1`）
- [ ] **忙态 `Cmd+Q` / 关闭拦截**：点击“检测登录”或“只读检测”执行期间按 `Cmd+Q` 或点击窗口关闭按钮，确认应用拒绝退出并弹出“操作进行中”提示，待操作完成后可正常退出
- [ ] **AboutSlint 与清理**：打开“关于”确认展示 `AboutSlint`；点击“清除已存账号…”确认钥匙串项已删除，再移除 `.app` 与临时目录 `rm -rf "${STAGE}"`

---

## 4. Android（`1.1.4 / versionCode=10` 持久签名候选）

> [!CAUTION]
> **禁止在保存了真实用户账号的手机上运行卸载、清数据（`pm clear`）或 instrumentation 测试。** 仅在一次性测试机或无真实数据的设备上执行首装测试；存有真实账号的设备仅允许同持久证书覆盖升级与本人授权只读操作。

### 4.1 持久签名产物离线检查（构建签名机）

```powershell
# 在持有受保护持久签名密钥的 Windows 构建机上验证已构建 release APK：
python .\scripts\android\verify_signed_apk.py `
  --apk .\android\app\build\outputs\apk\release\app-release.apk `
  --sdk $env:ANDROID_HOME `
  --java (Join-Path $env:JAVA_HOME 'bin\java.exe') `
  --certificate (Join-Path $env:LOCALAPPDATA 'SWUCheckin\ReleaseSigning\Android\preview.cer') `
  --output .\android\app\build\outputs\release-verification.json
```

核对输出结果：
- [ ] `certificate_sha256` 精确等于 `77ad72b44323fa7917470442e21fb258b5b8bc8a367e87c83ba6fa22d08f811a`
- [ ] `debuggable` 为 `false`，未含 `LockProbeService`、`DesignPreviewActivity`、`synthetic-test` 符号、Chaquopy/Python、`onnxruntime` 或 `slint`
- [ ] 双 ABI（`arm64-v8a` / `x86_64`）`libswu_android_ffi.so` 与 `libjnidispatch.so` 均通过 16 KB ELF LOAD 对齐与 `zipalign -c -P 16 4`

### 4.2 覆盖升级与真机（含 API 35 16 KB 设备）检查

1. **从 Python 1.1.4 覆盖升级**（如设备已有旧版 `SWUCheckin-1.1.4-android.apk` 并开启“记住账号”）：
   ```bash
   adb install -r path/to/SWUCheckin-rust-release.apk
   ```
   - [ ] 覆盖安装成功，未报签名冲突或版本降级错误
   - [ ] 打开 **SWU 查寝**，点击 **读取账号** 成功解密原 `SecureAccountStore`（AES-256-GCM + AAD）保存的账号与密码
2. **环境页与只读交互**（仅账号持有人本人操作）：
   - [ ] 打开运行环境自检页确认 `core_ready`、`ocr_not_loaded`、`tls_verification`、`formal_lock_contention`、`formal_lock_released` 通过
   - [ ] 切换至账号输入状态，确认系统截屏/录屏受 `FLAG_SECURE` 阻止
   - [ ] 点击 **只读诊断** 或 **查询今日状态**：弹出图形验证码框时，分别验证（a）取消/切后台立即中止登录，（b）输入验证码正常进入只读查询（确认不触发签到提交）
3. **API 35 16 KB 真机检查**：
   - [ ] 在支持 16 KB 页大小的 Android 15（API 35+）物理真机上验证启动、浅/深色、大字体与只读查询流程（注意保存好真实账号记录，不在生产手机上做清数据测试）

---

## 5. GitHub Actions（`checkin-rust.yml` opt-in 灰度）

> [!WARNING]
> `.github/workflows/checkin-rust.yml` 的 `workflow_dispatch` 会执行 `swu-checkin run --json`（正式签到路径）。仅由仓库所有者使用本人已配置的 Secrets 在符合校规的时间与在寝条件下触发测试，或仅在配置好非生产测试条件时核验失败与邮件告警路径。

### 5.1 触发与变体覆盖

1. 进入仓库 **Actions → 自动签到 (Rust 灰度) → Run workflow**：
   - 填写 `release_tag`（或 `artifact_run_id`，指向 Phase B 产出的 Rust CLI run）
   - 分别运行一次 `variant: no-ocr` 与一次 `variant: with-ocr`
2. 逐项核对运行日志与步骤输出：
   - [ ] `下载并校验 Rust CLI 发行包` 步骤先核对目标 tarball 与 `SHA256SUMS.txt`，再执行解压后二次 `sha256sum -c SHA256SUMS.txt`
   - [ ] `执行签到` 步骤输出合法 `schema_version=1` JSON，且 `swu-checkin actions-result` 返回 `0`
   - [ ] `汇总签到执行结果` 严格对齐 `outcome == success`、`exit_code == 0` 与 `status_code in {1, 2, 5}`
   - [ ] 全程日志中**没有任何**学号、密码、`SWUDK_AUTH_TOKEN`、cookie、ticket 或坐标信息泄露
   - [ ] 邮件告警分支验证：在未配置邮件或触发非 `1/2/5` 异常码时，核实 `检查邮件通知配置` / `发送通知邮件` / `最终状态检查` 行为（未因通知成功把失败 job 标绿）
   - [ ] 如使用 Telegram 通知，确认仅在独立部署验证固定脱敏模板投递，不把敏感缓存或凭据注入日志
