# Linux systemd 部署（`v3.1.0` Rust 原生版）

macOS 手动桌面预览请参见 [macOS 指南](docs/macos-desktop.md)，Android 手动客户端请参见 [Android 指南](docs/android-client.md)；这些前端不使用本文的 systemd timer。  
如果你想直接交给 AI Agent 完成部署、升级与探活，可直接参考 **[AI Agent 辅助部署指南](docs/agent-deployment.md)**。

本文适用于可信的长期在线 Linux 主机（`x86_64` 或 `aarch64`，`GLIBC >= 2.28`）。程序为一次性任务，不需要常驻 Web 服务；systemd timer 在北京时间 21:10、21:29、21:45 调度，后续运行会识别已签到状态。units 设置 `AccuracySec=30s`，不承诺精确到秒；主机关机、网络异常或学校服务不可用仍可能导致漏签。

> [!IMPORTANT]
> **v3.0.0 起默认采用官方编译的 Rust 原生二进制发行包**，不再需要目标服务器安装 Python、`uv` 或虚拟环境。只使用 [Maximora-byte/swu-checkin](https://github.com/Maximora-byte/swu-checkin) 同一稳定 tag 的发行压缩包与校验清单，不要混用第三方 fork 或不同版本的单元文件。

启用自动任务表示允许以后按时正式提交，不会每次再确认。程序优先使用学校提供的寝室坐标。学校只返回地址时，程序按校区和楼栋匹配地图结果，或使用此前验证的坐标；这些来源均不能证明本人实际位置。仅在能确保每次运行都符合学校规则时启用，不符合时提前停用。

## 部署模型

```text
swu-checkin.timer (21:10 / 21:29 / 21:45)
        ↓
swu-checkin.service (专用 swu-checkin 用户)
        ↓ /opt/swu-checkin-rust/bin/swu-checkin run
/var/lib/swu-checkin/status.json + checkin.lock + auth-token-cache + coordinate-history.json

可选：swu-checkin-notify.timer (21:50) → Telegram（Bot API 或 OpenClaw）/ 邮件汇总
```

安全边界：

- 安装包与二进制核对外层及包内两级 `SHA256SUMS.txt`；运行路径位于版本化 `/opt/swu-checkin-releases/<tag>` 目录，`/opt/swu-checkin-rust` 为可回滚 symlink；
- 如主机网络可稳健访问学校接口或希望携带 OCR，推荐使用 `with-ocr`（内含 `libonnxruntime.so`、`common_old.onnx` 与 `charset.json`，运行时按需懒加载，`≤ 25 MiB`）；无验证码直连需求时可选 `no-ocr`（`≤ 6 MiB`）；
- 主任务和 probe 使用无登录 shell 的 `swu-checkin` 用户；
- 账号密码（及可选临时预置 `SWUDK_AUTH_TOKEN`）保存在 `/etc/swu-checkin/credentials.env`，权限 `0600 root:root`；认证缓存另保存在 `/var/lib/swu-checkin/auth-token-cache`（POSIX `0600`），严禁把缓存当成普通状态文件分享；
- 正式服务显式使用 `/var/lib/swu-checkin/checkin.lock`（POSIX `flock` 与旧 Python 版互通），避免定时与手动并发；
- timer 设置 `Persistent=false`，主机错过窗口后不会补跑过期任务；
- 启用 timer 前必须通过只读 probe。运行锁不协调另一台主机或 GitHub Actions，同一账号只应保留一套正式自动调度。

---

## 1. 准备用户和目录

```bash
if ! id -u swu-checkin >/dev/null 2>&1; then
  sudo useradd --system --no-create-home --shell /usr/sbin/nologin swu-checkin
fi
sudo install -d -m 0755 /opt/swu-checkin-releases
sudo install -d -m 0700 -o root -g root /etc/swu-checkin
```

---

## 2. 下载、校验并安装 Rust 原生发行包

从 [Releases](https://github.com/Maximora-byte/swu-checkin/releases) 确认最新稳定 tag（如 `v3.1.0`），在服务器执行：

```bash
release_tag="v3.1.0"
arch="$(uname -m)"      # x86_64 或 aarch64
variant="with-ocr"      # 或 no-ocr
base_url="https://github.com/Maximora-byte/swu-checkin/releases/download/${release_tag}"
stage="$(mktemp -d)"

curl -fsSL -o "${stage}/SHA256SUMS.txt" "${base_url}/SHA256SUMS.txt"
tarball="$(awk -v a="$arch" -v v="$variant" '$2 ~ ("swu-checkin-.*-linux-" a "-" v "\\.tar\\.gz$") { print $2; exit }' "${stage}/SHA256SUMS.txt")"
test -n "$tarball"
curl -fsSL -o "${stage}/${tarball}" "${base_url}/${tarball}"

(
  cd "$stage"
  awk -v t="$tarball" '$2 == t && $1 ~ /^[0-9a-f]{64}$/ { print $1 "  " $2 }' SHA256SUMS.txt > outer.sha256
  test "$(wc -l < outer.sha256)" -eq 1
  sha256sum -c outer.sha256
)

release_dir="/opt/swu-checkin-releases/${release_tag}"
sudo rm -rf -- "${release_dir}.tmp"
sudo mkdir -p "${release_dir}.tmp"
sudo tar --no-same-owner -xzf "${stage}/${tarball}" -C "${release_dir}.tmp"
(cd "${release_dir}.tmp" && sha256sum -c SHA256SUMS.txt)
sudo chown -R root:root "${release_dir}.tmp"
sudo chmod 0755 "${release_dir}.tmp" "${release_dir}.tmp/bin" "${release_dir}.tmp/bin/swu-checkin"
sudo mv "${release_dir}.tmp" "$release_dir"

sudo ln -sfn "$release_dir" /opt/swu-checkin-rust.next
sudo mv -Tf /opt/swu-checkin-rust.next /opt/swu-checkin-rust
rm -rf -- "$stage"

sudo -u swu-checkin /opt/swu-checkin-rust/bin/swu-checkin --version
sudo -u swu-checkin /opt/swu-checkin-rust/bin/swu-checkin --help
```

> 离线核验最高 GLIBC 版本不超过 `2.28`：`readelf --version-info -W /opt/swu-checkin-rust/bin/swu-checkin | grep -oE 'GLIBC_[0-9]+\.[0-9]+' | sort -Vu`

---

## 3. 安装 units 与凭据录入工具

解包后的发行包自带配套的 `deploy/systemd/` units（对应仓库 `deploy/systemd-rust/`）：

```bash
sudo install -m 0644 /opt/swu-checkin-rust/deploy/systemd/swu-checkin.service /etc/systemd/system/swu-checkin.service
sudo install -m 0644 /opt/swu-checkin-rust/deploy/systemd/swu-checkin-rust-probe.service /etc/systemd/system/swu-checkin-probe.service
sudo install -m 0644 /opt/swu-checkin-rust/deploy/systemd/swu-checkin-rust-notify.service /etc/systemd/system/swu-checkin-notify.service
sudo install -m 0644 /opt/swu-checkin-rust/deploy/systemd/swu-checkin-rust-notify.timer /etc/systemd/system/swu-checkin-notify.timer
```

若为全新部署（尚未有 `swu-checkin.timer`），写入触发 timer（每日 21:10 / 21:29 / 21:45）：

```bash
sudo tee /etc/systemd/system/swu-checkin.timer >/dev/null <<'EOF'
[Unit]
Description=Run SWU dormitory check-in three times each evening

[Timer]
OnCalendar=*-*-* 21:10:00 Asia/Shanghai
OnCalendar=*-*-* 21:29:00 Asia/Shanghai
OnCalendar=*-*-* 21:45:00 Asia/Shanghai
AccuracySec=30s
RandomizedDelaySec=0
Persistent=false
Unit=swu-checkin.service

[Install]
WantedBy=timers.target
EOF
```

再创建一个调用 Rust `swu-checkin admin set-credentials` 的根命令封装（同时兼容后续管理凭据与 `--sync-notify`）：

```bash
sudo tee /usr/local/sbin/swu-checkin-set-credentials >/dev/null <<'EOF'
#!/bin/sh
exec /opt/swu-checkin-rust/bin/swu-checkin admin set-credentials "$@"
EOF
sudo chmod 0755 /usr/local/sbin/swu-checkin-set-credentials
sudo systemctl daemon-reload
systemd-analyze verify /etc/systemd/system/swu-checkin*.service /etc/systemd/system/swu-checkin*.timer
```

---

## 4. 安全录入凭据并启用 timer

```bash
sudo swu-checkin-set-credentials
```

账号输入回显，密码无回显二次确认；录入器原子写入 `0600 root:root` 的 `/etc/swu-checkin/credentials.env`，自动执行不提交签到的 `swu-checkin-probe.service`，通过后再按确认启用主 timer。

更换已有凭据前先停用两个 timer 并等待运行中的 service 退出。不要用 `echo` 把密码写入 shell 历史或提交到仓库。

### 可选：学校 OAuth 故障期间配置预置令牌（临时方案）

当学校 OAuth 登录链出现临时故障时，支持与旧版一致的两种应急通道（`SWUDK_USERNAME` 始终必填）：

1. **`credentials.env` 环境变量**：`sudoedit /etc/swu-checkin/credentials.env` 追加 `SWUDK_AUTH_TOKEN=<token>`（保留 `SWUDK_PASSWORD` 以便令牌失效时自动回退）。
2. **导入到 `auth-token-cache`**（不改 `credentials.env`）：
   ```bash
   sudo -u swu-checkin env \
     SWUDK_STATUS_FILE=/var/lib/swu-checkin/status.json \
     SWUDK_USERNAME='<学号>' \
     /opt/swu-checkin-rust/bin/swu-checkin import-token
   # 或标准输入：... /opt/swu-checkin-rust/bin/swu-checkin import-token --stdin
   # 清理缓存：... /opt/swu-checkin-rust/bin/swu-checkin clear-token
   ```

---

## 5. 可选 Telegram / 邮件日汇总

Rust 版内置 `swu-checkin-notify`（指向 `/opt/swu-checkin-rust/bin/swu-checkin` 的软链），支持直接调用 **Telegram Bot API（HTTPS）** 或 **SMTP 邮件**。将配置写入 `0600 root:root` 的 `/etc/swu-checkin/notify.env` 后，使用预检同步通知调度：

```bash
# sudoedit /etc/swu-checkin/notify.env 后执行（先确认凭证与路径权限再启用通知）
sudo swu-checkin-set-credentials --sync-notify
```

| 变量 | 用途 |
| --- | --- |
| `SWUDK_NOTIFY_CHANNEL` | 默认 `telegram`，也支持 `email` |
| `SWUDK_NOTIFY_TARGET` | Telegram 原生会话 ID（纯数字或 `@频道`）或收件邮箱 |
| `SWUDK_TELEGRAM_BOT_TOKEN` | Telegram 必填。直连 Bot API 需要 `<bot_id>:<secret>`，仅写于 root 私有配置 |
| `SWUDK_STATE_DIR` | 读取签到状态，默认 `/var/lib/swu-checkin` |
| `SWUDK_NOTIFY_STATE_DIR` | 专属投递记录目录，默认 `/var/lib/swu-checkin-notify` |
| `SWUDK_NOTIFY_DRY_RUN` | 设为 `1` 时仅校验配置与读权限，不联网、不落盘标记 |
| `SWUDK_NOTIFY_SEND_TIMEOUT` | 发送子进程总超时，默认 120 秒（允许 `30–180` 秒） |

> [!NOTE]
> **既有 OpenClaw 通知主机的无缝迁移说明**：如果当前服务器原本使用 Python 版 + `User=root` + OpenClaw（`notify.env` 中只有 `SWUDK_NOTIFY_TARGET` 而没有 `SWUDK_TELEGRAM_BOT_TOKEN`），升级主签到服务至 Rust `v3.1.0` 时**可以继续保留原有的 `swu-checkin-notify.service` 及 drop-in 不动**——Rust 与 Python 的 `/var/lib/swu-checkin/status.json` 格式（`0640`）完全双向兼容；如果打算改用原生 Bot API 直连通知，补充 `SWUDK_TELEGRAM_BOT_TOKEN` 后再安装 `swu-checkin-rust-notify.service` 并运行 `sudo swu-checkin-set-credentials --sync-notify`。

---

## 6. 验证

```bash
sudo systemctl start swu-checkin-probe.service
systemctl show swu-checkin-probe.service -p Result -p ExecMainStatus
systemctl list-timers swu-checkin.timer swu-checkin-notify.timer --no-pager
sudo -u swu-checkin /opt/swu-checkin-rust/bin/swu-checkin status --file /var/lib/swu-checkin/status.json
sudo journalctl -u swu-checkin-probe.service -n 50 --no-pager
sudo journalctl -u swu-checkin.service -n 100 --no-pager
sudo journalctl -u swu-checkin-notify.service -n 50 --no-pager
```

正式服务创建 `/var/lib/swu-checkin`（`0770 swu-checkin:swu-checkin`），原子写入 `status.json`（`0640`）。`probe` 是 oneshot，正常完成后显示 `inactive (dead)`，应通过 `Result=success` 与 `ExecMainStatus=0` 判断。提交日志前按 [故障排查](docs/troubleshooting.md) 脱敏，严禁泄露 `credentials.env`、`notify.env`、`auth-token-cache` 或 `coordinate-history.json`。

---

## 升级与回滚

### 从旧 Python `v2.4.1` 升级到 Rust `v3.1.0`（可保留回滚路径）

1. 记录旧目标并确认无任务正在运行：
   ```bash
   readlink -f /opt/swu-checkin
   systemctl is-active swu-checkin.service swu-checkin-probe.service swu-checkin-notify.service || true
   ```
2. 按上文第 2 步下载并验证 `v3.1.0` 到 `/opt/swu-checkin-releases/v3.1.0` 并原子更新 `/opt/swu-checkin-rust`（保留原 `/opt/swu-checkin -> .../v2.4.1` 目录）。
3. 备份原 unit 到 `/etc/swu-checkin/*.bak-v2.4.1` 后，切换 `swu-checkin.service` 与 `swu-checkin-probe.service` 至 Rust 路径（如仍沿用 OpenClaw，保留原 `swu-checkin-notify.service` 不变）。
4. `sudo systemctl daemon-reload` → `systemd-analyze verify` → `sudo systemctl start swu-checkin-probe.service` 验证通过。

### 从 Rust 回滚至 Python `v2.4.1`

```bash
sudo systemctl disable --now swu-checkin.timer swu-checkin-notify.timer 2>/dev/null || true
systemctl is-active swu-checkin.service swu-checkin-probe.service swu-checkin-notify.service || true
sudo cp -a /etc/swu-checkin/swu-checkin.service.bak-v2.4.1 /etc/systemd/system/swu-checkin.service
sudo cp -a /etc/swu-checkin/swu-checkin-probe.service.bak-v2.4.1 /etc/systemd/system/swu-checkin-probe.service
sudo systemctl daemon-reload
sudo systemctl start swu-checkin-probe.service
sudo systemctl enable --now swu-checkin.timer
sudo swu-checkin-set-credentials --sync-notify
```

（同日切换通知器时保留 `/var/lib/swu-checkin-notify` 与 `/var/lib/swu-checkin` 中的 `notified-*` / `notify-attempt-*` 防重标记，必要时次日再恢复通知 timer。）

---

## 故障排查与手动控制

- 停用调度：`sudo systemctl disable --now swu-checkin.timer` / `swu-checkin-notify.timer`
- unit 启动失败：检查 `/opt/swu-checkin-rust` symlink、二进制权限（`0755`）与 `credentials.env`（`0600 root:root`）
- 提示运行锁：已有正式实例在运行，等待退出，不要删除活跃 `checkin.lock`
- 更多排障见 [故障排查](docs/troubleshooting.md)，问题反馈请附版本号、状态码与脱敏日志提交至 [Issues](https://github.com/Maximora-byte/swu-checkin/issues)。
