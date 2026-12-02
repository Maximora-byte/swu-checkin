# Linux systemd 部署

macOS 手动桌面预览请参见 [macOS 指南](docs/macos-desktop.md)，Android 手动客户端请参见 [Android 指南](docs/android-client.md)；这些前端不使用本文的 systemd timer。

本文适用于可信的长期在线 Linux 主机。项目是一次性任务，不需要常驻 Web 服务；systemd timer 在北京时间 21:10、21:29、21:45 调度，后续运行会识别已签到状态。units 设置 `AccuracySec=30s`，不承诺精确到秒；电脑关机、网络异常或学校服务不可用仍可能导致漏签。

> [!IMPORTANT]
> 只使用 [Maximora-byte/swu-checkin](https://github.com/Maximora-byte/swu-checkin) 同一稳定 tag 的代码、文档、`uv.lock` 和 units。不要混用上游、第三方 fork 或不同版本的文件。

启用自动任务表示允许以后按时正式提交，不会每次再确认。程序优先使用学校提供的寝室坐标。学校只返回地址时，程序按校区和楼栋匹配地图结果，或使用此前验证的坐标；这些来源均不能证明本人实际位置。仅在能确保每次运行都符合学校规则时启用，不符合时提前停用。

升级后，旧坐标缓存只保留来源为学校的记录。旧版地图与派生历史记录需要重新匹配；无法确认楼栋时，本次签到会停止。

## 部署模型

```text
swu-checkin.timer (21:10 / 21:29 / 21:45)
        ↓
swu-checkin.service (专用 swu-checkin 用户)
        ↓
/var/lib/swu-checkin/status.json + checkin.lock + token cache

可选：swu-checkin-notify.timer (21:50) → Telegram 汇总
```

安全边界：

- Python 3.13，严格使用 `uv.lock`；
- 代码位于版本化 release 目录，`/opt/swu-checkin` 是可回滚 symlink；
- 主任务和 probe 使用无登录 shell 的 `swu-checkin` 用户；
- 账号密码（及可选临时预置 `SWUDK_AUTH_TOKEN`）保存在 `/etc/swu-checkin/credentials.env`，权限 `0600 root:root`；认证缓存另保存在 `/var/lib/swu-checkin/auth-token-cache`（POSIX `0600`），不能把缓存当成普通状态文件分享；
- 正式服务显式使用 `/var/lib/swu-checkin/checkin.lock`，避免定时与手动 service 并发；
- timer 设置 `Persistent=false`，主机错过窗口后不会补跑过期任务；
- 启用 timer 前必须通过只读 probe。

运行锁只协调同一主机上使用同一锁路径的进程，不能阻止 Actions、Windows 或另一台主机同时运行；同一账号应只保留一套正式自动调度。

## 1. 准备用户和目录

先安装 Git 与 [uv](https://docs.astral.sh/uv/getting-started/installation/)，然后：

```bash
if ! id -u swu-checkin >/dev/null 2>&1; then
  sudo useradd --system --no-create-home --shell /usr/sbin/nologin swu-checkin
fi
sudo install -d -m 0755 /opt/swu-checkin-releases
sudo install -d -m 0700 -o root -g root /etc/swu-checkin
```

服务使用 `ProtectHome=true`。虚拟环境引用的 Python 解释器也必须位于服务可读的系统路径，不能依赖 `/root`、`/home` 下的个人 Python。以下示例将 uv 管理的 Python 放在本项目独占、root 管理的 `/opt/swu-checkin-python`；不要将后面的递归权限命令用于已有共享 Python 或其他服务目录。安装目录配置见 [uv 文档](https://docs.astral.sh/uv/reference/storage/)。

```bash
uv_bin="$(command -v uv)"
sudo install -d -m 0755 /opt/swu-checkin-python
sudo env UV_PYTHON_INSTALL_DIR=/opt/swu-checkin-python \
  "$uv_bin" python install 3.13 --no-bin
```

## 2. 安装稳定 release

本文描述包含安全修复的版本。部署前，从发布页选择包含 `deploy/verify-installed-version.py` 和新通知单元的稳定标签，并将标签名写入 shell 变量 `release_tag`。升级已有实例时先按下文停用调度并等待现有任务结束。仍部署 v2.4.1 的机器应使用该标签随附的指南。[v2.4.1 部署指南](https://github.com/Maximora-byte/swu-checkin/blob/v2.4.1/DEPLOYMENT.md)

```bash
: "${release_tag:?请先设置已核对的稳定发行标签}"
release_dir="/opt/swu-checkin-releases/$release_tag"

sudo git clone --branch "$release_tag" --depth 1 \
  https://github.com/Maximora-byte/swu-checkin.git "$release_dir"
sudo env UV_PROJECT_ENVIRONMENT="$release_dir/.venv" \
  UV_PYTHON_INSTALL_DIR=/opt/swu-checkin-python \
  "$uv_bin" sync --locked --no-dev --no-editable --project "$release_dir" \
  --python 3.13 --managed-python
sudo chown -R root:root "$release_dir"
sudo chmod -R u=rwX,go=rX "$release_dir" /opt/swu-checkin-python
# 切换前校验入口所用环境中的发行元数据和实际导入版本；任一不符就停止。
sudo -u swu-checkin "$release_dir/.venv/bin/python" -I \
  "$release_dir/deploy/verify-installed-version.py" "$release_tag" || exit 1
sudo -u swu-checkin "$release_dir/.venv/bin/swu-checkin" --help
sudo ln -sfn "$release_dir" /opt/swu-checkin.next
sudo mv -Tf /opt/swu-checkin.next /opt/swu-checkin
```

`uv_bin` 使用上一步确认的 uv 路径，避免 `sudo` 的 PATH 找不到个人安装的 uv。`--no-editable` 将项目安装进虚拟环境；它不消除对基础 Python 解释器的依赖。`/opt/swu-checkin` 应为 symlink 或尚不存在，不能用此命令覆盖已有的真实目录。部署前可在 [Releases](https://github.com/Maximora-byte/swu-checkin/releases) 核对版本、CI 和资产。

## 3. 安装 units 与凭据录入器

```bash
sudo install -m 0644 /opt/swu-checkin/deploy/systemd/*.service /etc/systemd/system/
sudo install -m 0644 /opt/swu-checkin/deploy/systemd/*.timer /etc/systemd/system/
sudo install -m 0755 /opt/swu-checkin/deploy/swu-checkin-set-credentials.py \
  /usr/local/sbin/swu-checkin-set-credentials
sudo systemctl daemon-reload
```

先验证 unit：

```bash
systemd-analyze verify /etc/systemd/system/swu-checkin*.service \
  /etc/systemd/system/swu-checkin*.timer
```

## 4. 安全录入凭据并启用 timer

```bash
sudo swu-checkin-set-credentials
```

账号输入会回显，密码与再次确认使用无回显输入；录入器随后原子写入 `credentials.env`，启动不提交签到的 `swu-checkin-probe.service`。探测成功后才执行启用主 timer，并根据现有 `notify.env` 同步通知 timer。

更换已有凭据前先按下文停用两个 timer，并等待已经运行的 service 结束。录入器在探测前就替换旧凭据；探测失败不会还原旧文件，也不会关闭此前已经启用的 timer。失败后保持停用，修复凭据并重新探测，不要直接启用 timer。

不要用 `echo` 把真实密码拼进 shell 命令，也不要把凭据写入仓库或普通 `.env` 文件。

### 可选：学校 OAuth 故障期间配置预置令牌（临时方案）

当学校 OAuth 登录链出现临时故障（例如 2026-12-02 的 `:443` 跳转不匹配，获取方式与限制见 [故障排查](docs/troubleshooting.md)）时，可通过以下任一方式向 systemd 部署提供外部获取的 `fighter-auth-token`（`SWUDK_USERNAME` 始终必填，客户端会在线验证 `GET /gateway/fighter-middle/api/auth/user` 并强制要求 `student_id == SWUDK_USERNAME`）：

1. **写入 `/etc/swu-checkin/credentials.env`（保持 `0600 root:root`）**
   - 在已有 `SWUDK_USERNAME` 与 `SWUDK_PASSWORD` 基础上，使用 `sudoedit /etc/swu-checkin/credentials.env` 追加 `SWUDK_AUTH_TOKEN=<token>`。
   - `swu-checkin.service` 与 `swu-checkin-probe.service` 均读取该文件；环境变量提供的 `SWUDK_AUTH_TOKEN` **不会**写入 `TokenStore`。
   - 建议保留 `SWUDK_PASSWORD`：令牌过期（HTTP 401/403）时会记录 `"预置认证令牌已失效，回退至账号密码认证"` 并自动回退至缓存/密码认证；若移除密码，令牌过期会以状态 `4`（`data_error`，不重试）直接 fail-closed。学校恢复后从 `credentials.env` 删除该行即可。
2. **导入至 `/var/lib/swu-checkin/auth-token-cache`（不改动 `credentials.env`）**
   - 正式服务设置了 `SWUDK_STATUS_FILE=/var/lib/swu-checkin/status.json`，会自动使用同目录的 `auth-token-cache`。使用无回显 `getpass` 提示导入：
     ```bash
     sudo -u swu-checkin env \
       SWUDK_STATUS_FILE=/var/lib/swu-checkin/status.json \
       SWUDK_USERNAME='<学号>' \
       /opt/swu-checkin/.venv/bin/swu-checkin import-token
     ```
   - 或通过 `--stdin` 从标准输入读取（刻意不提供 `--token` 参数，勿用 `echo <token> | ...` 留痕在 shell 历史中，可重定向自 `0600` 临时文件并在导入后立即删除）：
     ```bash
     sudo -u swu-checkin env \
       SWUDK_STATUS_FILE=/var/lib/swu-checkin/status.json \
       SWUDK_USERNAME='<学号>' \
       /opt/swu-checkin/.venv/bin/swu-checkin import-token --stdin
     ```
   - `import-token` 在线核对学号通过后才原子写入 `0600` 缓存，不获取正式锁、不写 `status.json`、不提交签到。清理该缓存可使用同环境变量前缀运行 `clear-token`：
     ```bash
     sudo -u swu-checkin env \
       SWUDK_STATUS_FILE=/var/lib/swu-checkin/status.json \
       SWUDK_USERNAME='<学号>' \
       /opt/swu-checkin/.venv/bin/swu-checkin clear-token
     ```

`of.swu.edu.cn` 服务端 `fighter-auth-token` TTL 不公开（通常短于 24 小时），上述做法仅用于等待学校修复期间的临时应急，不是长期无人值守替代方案。勿将令牌写入命令行参数、日志、Issue 或普通 `.env` 文件。

## 5. 可选 Telegram 汇总

以下适用于包含通知隔离修复的版本。Telegram 直接通过 HTTPS 调用 Bot API。将机器人 token 和目标 chat ID 配置在 `0600 root:root` 的 `/etc/swu-checkin/notify.env`。旧 OpenClaw 用户可沿用同一个机器人和会话，需把该机器人的 token 放入新配置，将目标改为 Telegram 原生 chat ID 或支持的频道用户名。OpenClaw 配置别名和 topic 路由不会自动迁移。

首次配置时从示例创建文件。升级时直接编辑现有文件，保留原有邮件或超时设置。

```bash
# 仅首次安装执行
sudo install -m 0600 -o root -g root \
  /opt/swu-checkin/deploy/notify.env.example /etc/swu-checkin/notify.env
sudoedit /etc/swu-checkin/notify.env
sudo swu-checkin-set-credentials --sync-notify
```

| 变量 | 用途 |
| --- | --- |
| `SWUDK_NOTIFY_CHANNEL` | 默认 `telegram`，也支持 `email` |
| `SWUDK_NOTIFY_TARGET` | Telegram 原生会话目标或收件邮箱 |
| `SWUDK_TELEGRAM_BOT_TOKEN` | Telegram 必填。直接发送需要此 token，仅在 root 私有配置中输入 |
| `SWUDK_STATE_DIR` | 读取签到状态，默认 `/var/lib/swu-checkin` |
| `SWUDK_NOTIFY_STATE_DIR` | 专属投递记录目录，默认 `/var/lib/swu-checkin-notify`。手动测试请选择由当前用户独占的独立目录，并确保其上级目录不允许其他用户替换目录项 |
| `SWUDK_NOTIFY_DRY_RUN` | 设置为 `1` 时校验配置，不联网、不创建投递标记 |
| `SWUDK_NOTIFY_SEND_TIMEOUT` | 发送子进程总时限，默认 120 秒，可设为 30–180 秒 |

部署时安装同一版本的 Python 包、凭据录入器和通知 unit 后执行 `sudo systemctl daemon-reload`。新版 unit 使用独立的 systemd 动态用户，从签到组只读访问 `status.json`，专属状态目录为 `0700`。发送进程通过环境读取收件目标和固定模板正文。SMTP 配置示例见 [notify.env.example](deploy/notify.env.example)。

**升级当天的去重。** 切换前先停用旧通知 timer，等已启动的通知服务退出，保留旧状态目录中的原始标记。新版在首次正式运行时检查上海日期下两个渠道的旧 attempt 和完成标记，仅检查目录项是否存在，并将可能已发送的渠道记为隔离。迁移完成后只信任专属目录中的标记。若旧记录已丢失且当天可能已发送，等到下一个上海日再启用新版 timer。降级到旧版时也应等到下一天，以免旧版看不到新版记录。按上述步骤修改配置后运行 `sudo swu-checkin-set-credentials --sync-notify` 恢复调度。此检查不联系 Telegram。

通知器只读取普通文件，验证状态结构、数量、状态码和固定文案，缺失、过期或畸形状态生成固定提醒。每天每个渠道在启动发送前排他创建 `notify-attempt-YYYY-MM-DD`（邮件加 `-email`）。发送过程不确定时保留该记录，禁止自动补发。发送子进程成功则添加 `notified-YYYY-MM-DD`。该标记只表示发送接口接受此次请求，收件人实际送达或已读仍需另行核实。systemd 通过 `KillMode=control-group` 及 `TimeoutStartSec=210` 约束整个服务生命周期。

## 6. 验证

```bash
sudo systemctl start swu-checkin-probe.service
systemctl status swu-checkin-probe.service --no-pager -l
systemctl status swu-checkin.timer --no-pager -l
systemctl list-timers swu-checkin.timer swu-checkin-notify.timer --no-pager
```

查看非敏感状态：

```bash
sudo -u swu-checkin /opt/swu-checkin/.venv/bin/swu-checkin status \
  --file /var/lib/swu-checkin/status.json
```

查看日志：

```bash
sudo journalctl -u swu-checkin-probe.service -n 50 --no-pager
sudo journalctl -u swu-checkin.service -n 100 --no-pager
sudo journalctl -u swu-checkin-notify.service -n 50 --no-pager
```

正式服务创建 `/var/lib/swu-checkin`（`0770 swu-checkin:swu-checkin`），原子写入 `status.json`（`0640`）。它只保留当天最近 10 次顶层运行；probe 不写运行状态，首次正式运行前没有状态文件是正常情况。认证缓存为同目录的 `auth-token-cache`（POSIX `0600`，不是加密文件）；不得随状态文件一起上传或打印。

提供的 probe unit 会读取 `/etc/swu-checkin/credentials.env`（包括其中的 `SWUDK_AUTH_TOKEN`），但没有设置正式服务的 `SWUDK_STATUS_FILE`，因此不会读取 `/var/lib/swu-checkin/auth-token-cache`；它适合验证 `credentials.env` 与只读接口，不应拿它的成功证明正式服务缓存一定正常。若采用 `import-token` 写入 `/var/lib/swu-checkin/auth-token-cache`，验证该缓存时需以 `swu-checkin` 用户显式携带 `SWUDK_STATUS_FILE=/var/lib/swu-checkin/status.json` 执行只读 `probe`。

probe 是 oneshot，正常完成后通常显示 `inactive (dead)`；结合 `systemctl start` 的退出码、`Result` 和 `ExecMainStatus` 判断，不要仅凭 inactive 判为失败：

```bash
systemctl show swu-checkin-probe.service -p Result -p ExecMainStatus
```

不要把包含敏感数据的完整 journal 直接贴到公开 Issue。报告问题前按 [故障排查](docs/troubleshooting.md) 脱敏。

日志中的 `业务码已返回` 是隐私保护后的固定分类，不会显示学校返回的原值。`请求超时`、`连接异常` 或 `HTTP <状态>` 也只表示传输结果；遇到这些分类时先读取状态并运行只读 probe，不要连续手动启动正式 service。

## 升级与回滚

升级前保留当前 symlink 目标：

```bash
readlink -f /opt/swu-checkin
```

先记录原先启用的 timer，停用两者，并等待主任务、probe、notifier 均结束；停止 timer 不会终止已经运行的 service。不要为了升级中断可能正在提交的请求。把新 tag 按前面的安装步骤同步到新的 release 目录，但暂不切换 symlink，再执行下列步骤（`release_dir` 必须是新版本的绝对路径）：

```bash
sudo systemctl disable --now swu-checkin.timer swu-checkin-notify.timer
systemctl is-active swu-checkin.service swu-checkin-probe.service swu-checkin-notify.service
# 确认没有 activating/active/deactivating 的任务后，再执行：
# 切换前校验入口所用环境中的发行元数据和实际导入版本；任一不符就停止。
sudo -u swu-checkin "$release_dir/.venv/bin/python" -I \
  "$release_dir/deploy/verify-installed-version.py" "$release_tag" || exit 1
sudo -u swu-checkin "$release_dir/.venv/bin/swu-checkin" --help
sudo ln -sfn "$release_dir" /opt/swu-checkin.next
sudo mv -Tf /opt/swu-checkin.next /opt/swu-checkin
sudo install -m 0644 /opt/swu-checkin/deploy/systemd/*.service /etc/systemd/system/
sudo install -m 0644 /opt/swu-checkin/deploy/systemd/*.timer /etc/systemd/system/
sudo install -m 0755 /opt/swu-checkin/deploy/swu-checkin-set-credentials.py \
  /usr/local/sbin/swu-checkin-set-credentials
sudo systemctl daemon-reload
sudo systemd-analyze verify /etc/systemd/system/swu-checkin*.service \
  /etc/systemd/system/swu-checkin*.timer
sudo systemctl start swu-checkin-probe.service
```

probe 失败时保持 timer 停用。成功后只恢复原先有意启用的调度：主任务用 `sudo systemctl enable --now swu-checkin.timer`；原先启用通知时再运行 `sudo swu-checkin-set-credentials --sync-notify`。确认 probe 和 timer 正常后再考虑删除旧 release，不要删除仍被虚拟环境引用的 Python 安装。

回滚同样先停用 timer 并等待 service 结束，把 symlink 指回旧目录、重装旧 units 和凭据录入器、`daemon-reload`、重新 probe，再恢复原先的调度。

## 手动控制

停用自动签到与通知：

```bash
sudo systemctl disable --now swu-checkin.timer
sudo systemctl disable --now swu-checkin-notify.timer
```

这只停止未来调度，不会取消已经运行的正式签到或通知。

重新验证凭据并按配置恢复：

```bash
sudo swu-checkin-set-credentials
```

该命令在 probe 成功后已经同步通知 timer。若只修改 `notify.env`，使用 `sudo swu-checkin-set-credentials --sync-notify`，无需重新录入账号密码。

## 故障排查

- unit 无法启动：检查 `/opt/swu-checkin` symlink、虚拟环境和 `credentials.env` 权限；
- timer 没触发：检查 `systemctl list-timers` 和系统时钟；units 使用显式 `Asia/Shanghai`；
- 提示运行锁：已有正式 service 正在执行，等待结束，不要删除活跃锁文件；
- 状态 3/4：运行 probe、查看脱敏异常类型，并按 [故障排查](docs/troubleshooting.md) 处理；
- 通知未发：先确认签到状态文件，再检查 `notify.env` 的渠道、Telegram 原生目标和机器人 token。

本 fork 的 systemd、状态文件、锁和 notifier 由当前仓库独立维护；相关问题请提交到 [当前仓库 Issues](https://github.com/Maximora-byte/swu-checkin/issues)。
