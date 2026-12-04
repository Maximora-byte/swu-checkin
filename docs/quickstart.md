# 快速上手（`v3.0.1`）

自 `v3.0.0` 起，命令行推荐直接使用 **[Releases](https://github.com/Maximora-byte/swu-checkin/releases/latest)** 发布的独立 Rust 原生二进制，无需在本机安装 Python、`uv` 或 `ddddocr`。

- 想由 AI Agent 自动帮你安装与体检：见 **[AI Agent 辅助部署指南](agent-deployment.md)**
- Windows 桌面 / 免安装版：见 [Windows 桌面版](windows-desktop.md) 或 [Windows 免安装 ZIP](windows-portable.md)
- macOS / Android 客户端：见 [macOS 桌面预览](macos-desktop.md) 或 [Android 客户端](android-client.md)
- 长期服务器与云端自动化：见 [Linux systemd 部署](../DEPLOYMENT.md) 或 [GitHub Actions](../GITHUB_ACTIONS.md)

## 1. 获取可验证程序

### 方式 A（推荐）：下载官方 Rust 原生 CLI 发行包

从 [v3.0.1 Release](https://github.com/Maximora-byte/swu-checkin/releases/latest) 下载与系统架构匹配的压缩包及 `SHA256SUMS.txt`：

- Linux `x86_64` / `aarch64`：`swu-checkin-3.0.1-linux-<arch>-with-ocr.tar.gz`（含本地验证码识别与 `libonnxruntime.so`，`≤ 25 MiB`）或 `no-ocr.tar.gz`（`≤ 6 MiB`）；
- macOS 15：`swu-checkin-3.0.1-macos15-{arm64,x86_64}.tar.gz`；
- Windows x64：下载桌面包或便携包后，直接使用安装目录下的 `swu-checkin.exe`。

以 Linux / macOS 为例，核对哈希后解压运行：

```bash
sha256sum -c SHA256SUMS.txt --ignore-missing
mkdir -p ./swu-cli && tar -xzf swu-checkin-3.0.1-linux-x86_64-with-ocr.tar.gz -C ./swu-cli
(cd ./swu-cli && sha256sum -c SHA256SUMS.txt)
./swu-cli/bin/swu-checkin --version
```

### 方式 B：从源码构建 / 开发运行（Rust 或 Python 参考实现）

```bash
git clone https://github.com/Maximora-byte/swu-checkin.git
cd swu-checkin
git checkout v3.0.1

# 运行 Rust 原生 CLI（若未内置 OCR，可配合 SWU_OCR_DIR 与 ORT_DYLIB_PATH）
cargo run --locked -p swu-cli -- --help

# 或使用遗留 Python 3.13 参考实现
uv sync --locked --no-dev --python 3.13
uv run --locked --no-dev swu-checkin --help
```

> 项目不发布到 PyPI 或 crates.io。请始终从 [Maximora-byte/swu-checkin](https://github.com/Maximora-byte/swu-checkin) 获取源码和发行产物。

## 2. 运行只读检查

首次使用先运行只读配置核验：

```bash
swu-checkin setup
```

它会交互读取学号和无回显密码，检查认证、请假、学生信息、宿舍 schema 和今日任务接口；不会保存密码、创建自动任务或调用签到提交接口。再运行只读 `probe`：

```bash
swu-checkin probe
```

可能看到：

- `[0] 今日无签到记录`：当前没有可处理任务；
- `[2] 已签到`：学校端已经记录成功；
- `[5] 请假期间无需签到`：请假策略命中；
- `[6] 检测到待签到任务（未提交）`：任务存在，但 probe 按设计没有提交；
- `[3]` / `[4]`：按 [故障排查](troubleshooting.md) 处理，不要盲目重复正式运行。

`probe` 会复用有效 `auth-token-cache`；无 cache 或身份校验阶段失效时可能 fresh-auth 并更新本地 cache；若通过身份校验但在后续业务阶段失效，则 fail-closed 报错。

## 3. 正式运行一次

仅在本人确实在寝且符合校方规定时执行（程序沿用学校寝室坐标，不测量真实 GPS）：

```bash
swu-checkin run
```

正式运行流程：非阻塞获取本机运行锁 → 验证/恢复缓存 session → 检查请假与今日任务 → 待签到时读取学生与宿舍并校验 payload，最多发送一次签到提交 POST → 有界回读学校状态确认结果。

## 4. 无人值守凭据与 JSON 输出

临时环境变量示例（不要把真实密码写入 shell 历史或文件）：

```bash
export SWUDK_USERNAME="你的学号"
export SWUDK_PASSWORD="你的密码"
swu-checkin probe --json
```

持久化非敏感运行状态与 JSON 解析：

```bash
export SWUDK_STATUS_FILE="$PWD/status.json"
swu-checkin run --json
swu-checkin status --file "$PWD/status.json"
```

各入口凭据存储与安全模型见 [安全模型](security.md)，完整参数、退出码和排障分类见 [CLI 与状态码参考](cli-reference.md) 与 [故障排查](troubleshooting.md)。

## 5. 升级检查

1. 查看 [Releases](https://github.com/Maximora-byte/swu-checkin/releases) 说明并校验新包 `SHA256SUMS.txt`；
2. 不要把新版本二进制与旧版 `libonnxruntime.so` / `ocr/` 或不同版本的 systemd unit 混用；
3. 替换后依次执行 `swu-checkin --version`、`swu-checkin doctor` 与 `swu-checkin probe` 验证只读链路。
