# Linux systemd 部署

macOS 手动桌面预览请参见 [macOS 指南](docs/macos-desktop.md)，Android 手动客户端请参见 [Android 指南](docs/android-client.md)；这些前端不使用本文的 systemd timer。

本文适用于可信的长期在线 Linux 主机。项目是一次性任务，不需要常驻 Web 服务；systemd timer 在北京时间 21:10、21:29、21:45 调度，后续运行会识别已签到状态。units 设置 `AccuracySec=30s`，不承诺精确到秒；电脑关机、网络异常或学校服务不可用仍可能导致漏签。

> [!IMPORTANT]
> 只使用 [Maximora-byte/swu-checkin](https://github.com/Maximora-byte/swu-checkin) 同一稳定 tag 的代码、文档、`uv.lock` 和 units。不要混用上游、第三方 fork 或不同版本的文件。

启用自动任务表示允许以后按时正式提交，不会每次再确认。程序使用学校记录的寝室坐标，不测量本人实际 GPS、不能证明本人在寝；仅在能确保每次运行都符合学校规则时启用，不符合时提前停用。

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

以下示例固定使用稳定发行系列 [`v2.4.1`](https://github.com/Maximora-byte/swu-checkin/releases/tag/v2.4.1)，实际公开状态以发布页为准。部署前先在发布页核对实际 tag、资产与限制，并使用该 tag 的完整代码、文档、锁文件与 units。版本相同不代表某台服务器已经升级；构建与离线检查也不能替代部署后的只读 probe。升级已有实例时先按下文停用调度、等待现有任务结束，勿直接重复执行首次安装命令。版本范围见 [发行说明](docs/releases/v2.4.1.md)。

```bash
release_tag=v2.4.1
release_dir="/opt/swu-checkin-releases/$release_tag"

sudo git clone --branch "$release_tag" --depth 1 \
  https://github.com/Maximora-byte/swu-checkin.git "$release_dir"
sudo env UV_PROJECT_ENVIRONMENT="$release_dir/.venv" \
  UV_PYTHON_INSTALL_DIR=/opt/swu-checkin-python \
  "$uv_bin" sync --locked --no-dev --no-editable --project "$release_dir" \
  --python 3.13 --managed-python
sudo chown -R root:root "$release_dir"
sudo chmod -R u=rwX,go=rX "$release_dir" /opt/swu-checkin-python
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

Telegram 通知依赖 `/usr/bin/openclaw`，以及 root 账号下已经可用的 Telegram 通道（默认 account 为 `default`）。目标只写在 root-only 文件：

```bash
sudo install -m 0600 -o root -g root \
  /opt/swu-checkin/deploy/notify.env.example /etc/swu-checkin/notify.env
sudoedit /etc/swu-checkin/notify.env
sudo swu-checkin-set-credentials --sync-notify
```

必须先替换示例中的 `your-telegram-chat-id`。不要直接 `enable` notifier timer。`--sync-notify` 仅检查环境文件语法与 `SWUDK_NOTIFY_TARGET` 非空；缺失或无效会禁用 timer，但它不会核实收件人、登录状态或实际送达，示例占位符也会通过非空检查。

通知服务以 `root:swu-checkin` 运行，以读取 root 的 OpenClaw 配置并通过组权限读取状态；unit 清空 capabilities、启用 `NoNewPrivileges` 并限制可写路径。不要把主签到或 probe 服务改成 root，或放宽凭据/状态目录权限来修复通知。

### 通知入口与历史核对基线

以下为历史记录，不是当前实现的行为说明。记录 2026-10-16 对 Python 2.1.1 源码 `main@6ea33233f939f7367152e5a8570e0dcf2466423c` 的静态核对。之后的修复状态与具体行为应以实际使用的 commit 为准；版本字符串本身不证明某项修复已包含。

`swu-checkin-notify` 使用环境变量配置，没有 `--target`、`--dry-run` 等应用自身参数；不要把它当作 OpenClaw CLI 直接传参。

| 变量 | 默认值 | 含义 |
| --- | --- | --- |
| `SWUDK_STATE_DIR` | `/var/lib/swu-checkin` | 读取 `status.json`，并写入当天通知标记的目录 |
| `SWUDK_NOTIFY_TARGET` | 无，必填 | OpenClaw 目标；仅非空检查不证明收件人正确 |
| `SWUDK_NOTIFY_CHANNEL` | `telegram` | 传给 OpenClaw 的通道 |
| `SWUDK_NOTIFY_ACCOUNT` | `default` | 传给 OpenClaw 的账号 |
| `SWUDK_NOTIFY_DRY_RUN` | 关闭 | 恰为 `1` 时追加 OpenClaw `--dry-run`；该基线实现仍可能写当天标记 |

在上述核对基线中，发送器以 OpenClaw 进程退出码 `0` 判成功，不解析其 JSON 为平台送达回执。非零退出或 60 秒应用超时返回 `1`，缺少目标返回 `2`；已有当天标记则直接退出 `0`。发送后失败或超时仍可能已送达，不能据此自动补发。超时也不保证清理完整后代进程树。

截至 2026-10-16，[Issue #56](https://github.com/Maximora-byte/swu-checkin/issues/56) 的通知失败原因仍未定位；增加安全诊断与进程组清理的 [PR #57](https://github.com/Maximora-byte/swu-checkin/pull/57) 仍是未合并。后续请以该 PR 的合并状态和所用 commit 为准；合并不代表生产实例已部署。排查见 [通知与送达不确定性](docs/troubleshooting.md#telegram-通知未到或超时)。

### 当前通知汇总与送达边界

以下隔离记录与 cgroup 生命周期保护要求使用包含 PR #57 的源码 commit，并同时安装该 commit 的通知 unit；旧 `v2.1.1` tag 不包含这些后续修复；本文 `v2.4.1` 安装示例已包含。不要仅按版本字符串判断保护已生效。

通知按上海日期汇总已有运行记录：当天任一条状态 1/2 优先报告成功；否则有状态 5 时报告请假；否则报告最后失败，缺失或过期状态也会发出提醒。启动 CLI **之前**以排他创建方式写入 `notify-attempt-YYYY-MM-DD`（`0600`，内容为 `delivery_unverified`，文件 flush/fsync）；它是保守的防重发隔离记录，不是送达回执。存在该记录时，即使为空、上次启动失败或进程中断，也拒绝再次发送并退出 `1`；状态不可写则不启动 CLI。OpenClaw 命令返回 0 后仍按既有契约写入 `notified-YYYY-MM-DD`（`0600`），已有该完成标记则跳过并退出 `0`；它只表示 CLI 曾正常退出，不代表平台送达或收件人已读。失败或超时不写成功标记，保留 attempt。手动提前运行会占用当天通知机会；`SWUDK_NOTIFY_DRY_RUN=1` 沿用既有成功标记语义，也会创建 attempt，不应在正式状态目录中试发。没有自动过期或重试；只有经授权且核实收件端后才可人工处理 attempt，不能通过删除记录盲目补发。此机制不追溯拦截升级前没有 attempt 的历史调用，也不承诺跨文件系统故障/掉电的 exactly-once 送达。

发送失败诊断与进程清理边界见 [Telegram 汇总排障](docs/troubleshooting.md#telegram-汇总失败或超时)：启动后的非零退出/超时保守视为送达未知，不自动重试；CLI 原始输出不进入日志。应用内 POSIX 清理仍只覆盖原进程组，**应用返回不是整树生命周期完成**。此版本通知 unit 明确设置 `KillMode=control-group`、`TimeoutStopSec=3`、`SendSIGKILL=yes`；oneshot 主程序退出后，systemd 在短 stop 预算内清理所有 remaining workers，包括普通 detached/setsid 后代，再完成 unit。保留 60 秒发送预算与 `TimeoutStartSec=90` 服务启动上限，不放宽沙箱、不委托 cgroup、不默认调用 root systemd-run。需要同时安装新版 unit；独立 Python、非 systemd 或旧 unit 仅保留组/子进程兼容路径，绝不宣称整树保证。保证限于不能特权迁移出本 cgroup 的可信 CLI；不是对恶意 root 代码的安全隔离承诺。必须等待完整服务 job、核对终态与 cgroup 已空，不能仅以 marker 或 CLI exit 0 判定。合成真实 systemd 验收见 `tests/test_notify_service_lifecycle.py`（维护者显式 `SWU_TEST_SYSTEMD=1 uv run --locked pytest tests/test_notify_service_lifecycle.py -q`，仅禁网 `swu-fixture-*`，不读取真实配置或发送）。不要全局设置第三方 no-respawn 标志、增加发送超时或把 exit 0 冒充平台回执来制造成功。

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
- 通知未发：先确认签到状态文件，再检查 `notify.env` 和 OpenClaw Telegram 通道。

本 fork 的 systemd、状态文件、锁和 notifier 由当前仓库独立维护；相关问题请提交到 [当前仓库 Issues](https://github.com/Maximora-byte/swu-checkin/issues)。
