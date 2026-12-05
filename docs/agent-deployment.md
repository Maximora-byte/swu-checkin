# AI Agent 辅助部署指南（`v3.1.0` Rust 原生版）

本指南提供可直接复制给 **Antigravity、Claude Code、Codex、OpenClaw、Cursor** 等 AI 编程/运维 Agent 的标准提示词模板。Agent 将自动完成下载核验、兼容性部署、只读探活与回滚保护，减少人工配环境与敲命令出错的风险。

---

## 使用前准备

1. **安全与合规边界（内置于每条提示词）**：
   - Agent 绝对禁止打印、回显或提交任何真实学号、密码、`fighter-auth-token`、Bot Token、密钥证书或宿舍坐标到终端日志、Markdown 文档或 Git 仓库；
   - 未经账号持有人明确授权，Agent 只能执行 `status`、`doctor`、`probe`、`--self-test` 等**只读**验证，严禁擅自提交正式签到；
   - 严禁绕过 Windows SmartScreen、macOS Gatekeeper（禁止 `xattr -cr`）或任何权限检查；
   - 本工具沿用学校接口记录的寝室坐标，不测量真实 GPS，仅可在本人确实在寝且符合校方规定时启用自动签到。
2. **你只需要提供给 Agent**：
   - Linux 部署：服务器 SSH 地址（或直接在目标机执行）；如需首次录入凭据，**凭据请由你本人按提示在交互终端无回显输入**，不要直接把明文密码发进聊天或写进脚本。
   - Windows / macOS 部署：说明要装 **Setup 安装版** 还是 **Portable 免安装版**，以及是否需要开启计划任务。

---

## 场景一：Linux 服务器全新部署 / Python → Rust `v3.1.0` 无缝升级

适用对象：长期在线 Linux 主机（`x86_64` 或 `aarch64`，systemd 调度）。复制下面整段发给你的 Agent：

```text
请帮我把这台 Linux 服务器上的 swu-checkin 部署（或从旧 Python 版升级）到 Maximora-byte/swu-checkin 官方最新 Rust 版 v3.1.0。请严格遵守以下要求与安全边界：

1. 环境侦察（只读，严禁打印敏感值）：
   - 检查 `uname -m`（只支持 x86_64 或 aarch64）、`ldd --version`、`/opt/swu-checkin*`、`/var/lib/swu-checkin*`、`/etc/systemd/system/swu-checkin*` 及当前 timer/service 状态。
   - 禁止输出 `/etc/swu-checkin/credentials.env`、`/etc/swu-checkin/notify.env`、`auth-token-cache` 或 `coordinate-history.json` 的任何内容；如需确认变量名，仅检查键名不输出值。
   - 如果当前 `swu-checkin.service` 或 `swu-checkin-notify.service` 正在运行（active），等待其自然结束后再操作，绝不强行中断。

2. 下载并双重校验 v3.1.0 原生包：
   - 根据 `uname -m` 从 `https://github.com/Maximora-byte/swu-checkin/releases/download/v3.1.0/` 下载 `swu-checkin-3.1.0-linux-<arch>-with-ocr.tar.gz` 与 `SHA256SUMS.txt`。
   - 先用 `sha256sum -c` 核对压缩包外层 SHA-256；解压到 `/opt/swu-checkin-releases/v3.1.0`（属主 `root:root`，权限 `0755`）后，再进入目录执行 `sha256sum -c SHA256SUMS.txt` 校验内层全部文件（含 `bin/swu-checkin`、`lib/libonnxruntime.so`、`ocr/common_old.onnx`、`ocr/charset.json`、`ocr/ocr-manifest.json`）。
   - 用 `sudo ln -sfn` + `sudo mv -Tf` 原子切换软链 `/opt/swu-checkin-rust -> /opt/swu-checkin-releases/v3.1.0`。
   - 如果是旧版升级：原 `/opt/swu-checkin` Python 目录与软链完整保留不动，方便随时秒级回滚。

3. 配置与切换 systemd unit（兼容现有 OpenClaw 通知与直连 Bot API）：
   - 备份现有 `/etc/systemd/system/swu-checkin*.service` 与 `.timer` 到 `/etc/swu-checkin/*.bak-pre-rust`（若尚无备份）。
   - 如果尚未安装 `swu-checkin.timer` / `swu-checkin.service` / `swu-checkin-probe.service`，从 `/opt/swu-checkin-rust/deploy/systemd/` 安装（Rust 版 unit）。
   - 如果是升级：`swu-checkin.service` 与 `swu-checkin-probe.service` 切换到 `/opt/swu-checkin-rust/bin/swu-checkin`（保持 `User=swu-checkin`、`WorkingDirectory=/opt/swu-checkin-rust`、`EnvironmentFile=/etc/swu-checkin/credentials.env`、`SWUDK_STATUS_FILE=/var/lib/swu-checkin/status.json`、`SWUDK_LOCK_FILE=/var/lib/swu-checkin/checkin.lock`）。
   - 关键通知兼容判断：
     * 检查 `/etc/swu-checkin/notify.env` 是否配置了 `SWUDK_TELEGRAM_BOT_TOKEN`（直连 Telegram Bot API）或存在原有 `User=root` 的 OpenClaw drop-in / `/root/.openclaw`。
     * 如果当前使用 OpenClaw 发送通知（未配置 `SWUDK_TELEGRAM_BOT_TOKEN`），请明确告知我并保留原 `swu-checkin-notify.service` 及其 drop-in 不动（Rust `status.json` 与 Python 完全互通）；仅当配置了直连 Bot Token 或邮件通知且我要迁移通知器时，才切换到 `deploy/systemd/swu-checkin-rust-notify.service`。
   - 执行 `sudo systemctl daemon-reload` 和 `sudo systemd-analyze verify`。

4. 验收测试（先离线再只读，不主动触发正式签到）：
   - 离线测试：`sudo -u swu-checkin /opt/swu-checkin-rust/bin/swu-checkin --version`（应为 `3.1.0`）以及 `status --file /var/lib/swu-checkin/status.json`（如文件存在）。
   - 如尚未配置凭据 `/etc/swu-checkin/credentials.env`，停下来指导我本人用无回显命令安全录入，不要代替我把密码写入 shell 历史。
   - 凭据就绪后，运行一次只读探活：`sudo systemctl start swu-checkin-probe.service` 并检查 `Result=success` 与脱敏 journald 日志。
   - 确认 `swu-checkin.timer`（21:10 / 21:29 / 21:45 Asia/Shanghai）已启用且无重复并发调度。

5. 最终汇报：
   - 给出实际执行的 SHA-256 校验结果、各 unit 验证结果、`probe` 只读输出（脱敏）以及一行回滚命令。
```

---

## 场景二：Windows 10/11 桌面安装 / 免安装版部署与从 v2.4.1 原地升级

适用对象：Windows 10/11 x64 个人电脑。复制以下内容发给 Agent（替换你的需求为「安装版」或「免安装版」）：

```text
请帮我在当前 Windows x64 电脑上安装（或从旧版 v2.4.1 原地升级）swu-checkin v3.1.0 Rust 原生桌面版（目标：【Setup 安装版 / Portable 免安装版】）。请严格遵守以下要求：

1. 下载与完整性校验：
   - 从 `https://github.com/Maximora-byte/swu-checkin/releases/download/v3.1.0/` 下载对应包（`SWUCheckin-3.1.0-win-x64-Setup.exe` 与/或 `SWUCheckin-3.1.0-win-x64-Portable.zip`）及 `SHA256SUMS.txt` 到独立临时目录。
   - 在 PowerShell 中校验 `Get-FileHash -Algorithm SHA256` 与 `SHA256SUMS.txt` 完全一致；若文件哈希不匹配立即终止。
   - 如果仓库在本地，运行 `scripts/windows/verify-rust-upgrade.ps1` 在隔离沙箱验证中文路径解包、OCR 模型资产（`ocr/common_old.onnx`、`ocr/charset.json`、`ocr/ocr-manifest.json`）、`CompanyName=MatchAll` 和 `--self-test`。

2. 升级前停用与数据保护：
   - 检查是否存在正在运行的 `SWUCheckin.exe` 或 `swu-checkin.exe`；若有请先通知我或优雅退出。
   - 检查计划任务 `SWUCheckin-Desktop`（以及是否存在旧脚本 `SWUCheckin-Daily`）。不要删除或修改 `%LOCALAPPDATA%\SWUCheckin\` 下的 `desktop-credentials.dpapi`、`auth-token-cache`、`status.json` 和 `coordinate-history.json`。
   - **严禁运行旧版 Python 脚本中的 `scripts/windows/uninstall.ps1`**（该脚本会清空 `%LOCALAPPDATA%\SWUCheckin`）。
   - 如果触发 Windows SmartScreen 拦截（v3.1.0 仍未做 Authenticode 签名），如实说明风险并由我本人决定继续，不要关闭 Defender 或修改安全策略。

3. 安装与离线复核：
   - 安装版使用默认 `%LOCALAPPDATA%\Programs\SWUCheckin`（当前用户权限，无需 UAC）；免安装版完整解压到固定本地英文或中文路径目录（保持 `SWUCheckin\` 目录内全部文件与 `ocr\`、`onnxruntime.dll` 同在）。
   - 核对安装目录内的 `SWUCheckin.exe --self-test` 返回退出码 `0`（不触网、不写用户数据），`swu-checkin.exe --version` 显示 `3.1.0`。
   - 不要替我启用定时自动签到；打开图形窗口后由我自己核对原有 DPAPI 账号恢复情况，并在界面点击“检测登录”或“只读检测”。
```

---

## 场景三：macOS 15 原生桌面预览版部署（`arm64` / `x86_64`）

适用对象：Apple Silicon 或 Intel macOS 15+ 设备。发给 Agent：

```text
请帮我在当前 macOS 15 设备上验证并放置 swu-checkin v3.1.0 Rust 原生预览包。严格遵守安全边界：

1. 检查本机架构 `uname -m`（`arm64` 或 `x86_64`），从 `https://github.com/Maximora-byte/swu-checkin/releases/download/v3.1.0/` 下载对应架构的 `SWUCheckin-3.1.0-macos15-<arch>-preview.zip`（以及按需 `swu-checkin-3.1.0-macos15-<arch>.tar.gz`）和 `SHA256SUMS.txt`。
2. 执行 `shasum -a 256 -c` 核对所下载文件哈希完全一致。
3. 使用 `ditto -x -k`（不要用普通 unzip 以免丢失资源属性/符号链接语义）解压 `.app`。
4. 执行离线校验（不访问学校、不读取系统钥匙串）：
   - `lipo -archs SWUCheckin.app/Contents/MacOS/SWUCheckin` 与本机架构一致；
   - `codesign --verify --deep --strict SWUCheckin.app` 通过（确认为 ad-hoc 未公证预览）；
   - `SWUCheckin.app/Contents/MacOS/SWUCheckin --self-test` 退出 `0`；
   - `SWUCheckin.app/Contents/MacOS/SWUCheckin --scheduled` 严格返回退出码 `1`。
5. 注意：**绝对不要运行或建议我运行 `xattr -cr` 或关闭 Gatekeeper**。放置到我指定的应用目录后，由我按 Apple 官方说明首次打开并在界面中自行管理钥匙串凭据与手动检测/签到。
```

---

## 场景四：GitHub Actions 无服务器多账号自动签到部署

适用对象：无自备 Linux 主机的用户。把这段话连同你的 Fork 仓库地址发给 Agent：

```text
请帮我按 Maximora-byte/swu-checkin v3.1.0 的 GitHub Actions 方案检查/配置我的 fork 仓库（地址：【你的 fork URL】）：

1. 核对我的 fork `.github/workflows/checkin.yml` 已同步到 Maximora-byte/swu-checkin `v3.1.0` Rust 原生版本（每天北京时间 21:10 / 21:29 / 21:45 运行，自动从 Maximora-byte/swu-checkin 下载 `with-ocr` Linux Rust CLI 并执行双层 SHA-256 校验，无需安装 Python/uv）。
2. 检查我需要配置的 GitHub Secrets 清单（你只检查配置名称指导我自己去 GitHub Settings → Secrets 填写，不要要求我把密码发给你）：
   - 单账号必填：`SWU_USERNAME`、`SWU_PASSWORD`（或临时应急令牌 `SWU_TOKEN`）
   - 多账号示例：指导我修改 `matrix.account`（`name` 用脱敏代号如 `"账号1"` / `"账号2"`，切勿写学号或真名）
   - 可选异常邮件告警：`MAIL_SERVER`、`MAIL_PORT`、`MAIL_USERNAME`、`MAIL_PASSWORD`、`NOTIFY_EMAIL`
3. 提醒我仅在确认本人符合校规且在寝时，手动触发一次 **Actions → 自动签到 → Run workflow** 验证整条链路（`variant` 选 `with-ocr`，`release_tag` 为 `v3.1.0`），并检查日志中无任何账号/密码/token 泄露。
```

---

## 场景五：日常运维巡检、排障与回滚（Linux 服务器）

把这段发给 Agent 即可做无副作用体检（不触发提交、不泄密）：

```text
请登录我的 swu-checkin Linux 服务器做一次完整只读体检：
1. 检查 `/opt/swu-checkin-rust`、`/opt/swu-checkin` 指向及 `swu-checkin --version`；
2. 读取 `/var/lib/swu-checkin/status.json`（通过 `swu-checkin status --file /var/lib/swu-checkin/status.json`）及权限（确认 `0640 swu-checkin:swu-checkin`）；严禁读取或打印 `auth-token-cache`、`coordinate-history.json`、`credentials.env`、`notify.env` 内容；
3. 拉取最近 3 天 `swu-checkin.service` 与 `swu-checkin-notify.service` 的 journald 脱敏日志与 `MemoryPeak` / `CPUUsageNSec`；
4. 检查 `systemctl list-timers 'swu-checkin*' --all`；
5. 触发一次只读 `sudo systemctl start swu-checkin-probe.service` 确认当前学校接口与登录链是否正常；
6. 若发现 Rust 版存在阻塞问题且需要立即回滚，不要犹豫，按我确认后的指示用 `/etc/swu-checkin/*.bak-v2.4.1` 恢复旧 Python unit 并重载，保持当天通知标记不动。
```
