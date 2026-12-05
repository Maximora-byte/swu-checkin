# 故障排查

先记录版本/tag 或 commit SHA、平台、运行方式、北京时间、业务状态码、进程退出码和安全 `stage`。不要记录账号值、密码、token、验证码、ticket、完整回调 URL、宿舍地址、坐标或原始 API body。

本文以所在源码 commit 为准。当前 Python/Windows 版本为 **2.4.1**，Android 为 **1.1.4**，开发者为 MatchAll；报错时同时核对 tag/commit、实际包和签名。下载与平台支持范围见 [v2.4.1](releases/v2.4.1.md)，历史失败与旧版证据按各自发行记录保留。

## 基础检查顺序

在已经安装命令的环境执行；源码环境可在命令前加 `uv run --locked --no-dev`：

```bash
swu-checkin --help
swu-checkin status
swu-checkin doctor
swu-checkin probe
```

普通本地 run 默认不写状态，第一条状态查询可能没有记录；需要时使用 `status --file PATH`。systemd 部署再检查：

```bash
systemctl status swu-checkin.timer --no-pager -l
systemctl status swu-checkin.service --no-pager -l
sudo journalctl -u swu-checkin.service -n 100 --no-pager
sudo -u swu-checkin /opt/swu-checkin/.venv/bin/swu-checkin status --file /var/lib/swu-checkin/status.json
```

`doctor` 默认使用 fresh authentication，也支持可选环境变量 `SWUDK_AUTH_TOKEN`，但不读写 token cache；认证通过后分别检查请假、学生、宿舍和任务接口，全部检查通过才退出 `0`。它不表示现在有任务或本人在寝。`probe` 不提交签到或写正式运行状态，但可能更新或清理初始身份校验失效的 cache；业务读取阶段才失效的 cache 不自动恢复。上述命令（以及 `qr-login` / `import-cookie` / `import-token` / `clear-token`）均不会获取正式运行锁（`RuntimeLock`）、不写 `status.json`、不提交签到。

## 状态码 3：登录失败

账号凭据被拒绝、验证码识别/校验最终失败会映射为 3。先检查凭据来源和 Secret/环境变量名称，再在学校官方入口确认账号能否正常登录；不要凭一个聚合状态断言账号锁定或密码一定错误。

Windows DPAPI 解密问题属于本地凭据加载问题，不一定产生业务状态 3。任务必须由保存密文的同一 Windows 用户运行；若界面提示无法解密，应在该用户下重新保存，不能复制其他机器的密文。

不要通过命令行参数直接写密码。CLI 的 `setup` 总是交互读取账号密码；其他业务命令优先读环境变量，缺项才询问。凭据拒绝和最终验证码失败不会由外层业务重试反复尝试；验证码内部仍有有限重试。

## 状态码 4：网络错误或数据异常

状态 4 是 fail-closed 聚合状态，不等于“重试一定能解决”。可能来自：

- 网络 timeout、DNS、TLS、连接错误或学校 HTTP 异常
- 非 JSON、缺字段、schema 或 OAuth/CAS 登录链变化
- ticket/token 交换或身份绑定校验失败
- 请假分页完整性、任务、宿舍或提交结果无法安全确认
- cached session 在业务接口失效，且当前模式不允许恢复或恢复后仍失败

先看阶段，再运行一次只读诊断；不要连续手动正式运行：

| 安全阶段 | 对应边界 | 建议 |
| --- | --- | --- |
| `auth` | fresh authentication / OAuth/CAS | 检查官方登录与网络；若遇 2026-12-02 `:443` 跳转故障见下文应急授权方案；仅提供脱敏认证结构 |
| `token_validation` | token 的学生身份校验 | 核对 `SWUDK_USERNAME` 是否与令牌归属学号一致，对比 `doctor` 与 `probe`；不要贴 token |
| `leave` | 请假读取、分页和策略 | 未确认完整性或状态时不会假定无请假 |
| `transition` | 今日任务读取与待签到校验 | 无任务是 code 0；非法任务结构是 code 4 |
| `student_profile` / `dormitory` | 构造提交前的学生/宿舍校验 | 结构不明时停止，不手改 payload |
| `submit` | 签到表单提交 | 可能已到学校，先看回查结果，勿立即重复提交 |
| `confirm` | 提交后的只读状态确认 | 未确认不代表学校一定没收到；等待并只读核实 |

正式调用默认最多 3 次外层尝试，只对无任务、认证网络分类和提交前可识别的瞬时传输错误重试；schema、JSON、未知业务结构及非瞬时业务错误不会盲目重试。完整规则见 [CLI 参考](cli-reference.md)。

不要把所有数据错误都解释为 token 失效。初始身份校验可以处理明确 token 拒绝/账号绑定不一致；通过初始校验后的 cached session 只有在提交前收到明确 HTTP 401/403 或顶层业务 `code` 401/403 时，正式流程才清 cache 并 fresh-auth 一次。若旧发行版不含当前修复，升级时应一起更新代码、文档和锁文件；不要仅手动清除所有状态。

## 2026-12-02 学校 OAuth `:443` 故障与应急授权方案

### 现象与成因

2026-12-02 起，`of.swu.edu.cn` 下发的授权跳转中 `redirect_uri` 携带显式默认端口 `:443`，而 `uaaap.swu.edu.cn`（`SWU_CAS2_FEDERAL`）将其判定为 `未认证授权的服务`。客户端按安全边界拒绝非预期状态，在 OAuth 发现流程 Stage 2 触发 `OAuthDiscoveryError (unexpected_status)`（业务状态码 `4`，`stage=auth`）。

仅在客户端剥离 `:443` 并不能解决该服务端配置不匹配：强行去除 `:443` 后，最终跳回 `of.swu.edu.cn` 回调时会触发学校服务端 `500 第三方授权异常`。因此客户端不会猜测式篡改回调 URL。详细协议边界见 [OAuth 登录发现说明](oauth-login-discovery.md)。

### 方案 A（首选）：钉钉扫码登录（CLI `qr-login` / 桌面端「钉钉扫码登录」）

纯 HTTPS 协议直连 `of.swu.edu.cn` 钉钉 OAuth 入口与 `login.dingtalk.com` 二维码长轮询，**不依赖任何浏览器、不依赖图形界面**（适用于无头 Linux 服务器 / SSH 终端以及仅有 Safari 的 macOS 终端）：

- **CLI**：设置或交互输入 `SWUDK_USERNAME` 后运行：
  ```bash
  swu-checkin qr-login                    # 默认超时 120 秒（合法范围 1–120）
  swu-checkin qr-login --invert           # 若浅色终端识别异常或方块对比度反了，可传 --invert
  ```
  终端使用 UTF-8 半块字符绘制二维码；如方块对齐异常，请切换等宽字体或加 `--invert`。受 `of.swu.edu.cn` 端 `state` 生命周期限制，单次二维码有效上限 **120 秒**；超时、取消或刷新重扫必须重新运行 `swu-checkin qr-login` 拉取新会话。
- **Windows / macOS Slint 桌面端**：填入账号（密码可留空）后点击**「钉钉扫码登录」**，在 Slint 窗口内直接扫码，界面实时反馈扫码与确认状态（120 秒超时可点**「刷新二维码」**重新生成 `state` 和二维码）。

确认登录后，客户端严格经 `resolve-cas-return` → `exchange-token` → `GET /gateway/fighter-middle/api/auth/user` 验证 `student_id == SWUDK_USERNAME`，校验通过才原子写入平台 `TokenStore`（Linux/macOS CLI 为 `0600` 文件缓存，Windows 为当前用户 DPAPI 保护；macOS 桌面端仅写入当前窗口进程 `MemoryTokenStore` 内存，不落盘）。

### 方案 B：导入浏览器 CAS Cookie（Safari / 短信或邮箱验证码登录 / 钉钉扫码异常保底）

适配 **Safari** 或通过短信/邮箱验证码在浏览器登录的用户，也可作为钉钉扫码临时异常时的保底入口：

1. 在可信浏览器中打开 `https://of.swu.edu.cn/` 并完成登录（等待跳回 `https://of.swu.edu.cn/#/...`）。
2. 从浏览器开发者工具中复制发往 `https://of.swu.edu.cn/...` 请求的 `Cookie` 请求头（或包含 `TGC` / `CASTGC` / `SESSION` / `JSESSIONID` 的 Cookie 字段；切勿提交到非 `of.swu.edu.cn` 页面）。
3. 选择以下任一入口导入：
   - **CLI**：运行 `swu-checkin import-cookie`（无回显交互输入）或 `swu-checkin import-cookie --stdin`（需事先设置 `SWUDK_USERNAME` 环境变量）。刻意不提供 `--cookie` 命令行参数，输入限定 `≤ 4096` 字节，且**绝不自动读取系统 Safari/Chrome/Edge 浏览器 Cookie 数据库**。
   - **Windows / macOS 桌面端**：点击**「导入令牌/Cookie…」**，在弹窗中切换至 Cookie 模式后粘贴提交（输入框始终遮罩，并在确认、取消或关闭时立即清空）。

客户端仅提取白名单 CAS 会话 Cookie（`TGC` / `CASTGC` / `SESSION` / `JSESSIONID`），仅向 `https://of.swu.edu.cn/cas/login` 发送请求换取全新 `fighter-auth-token` 并核验 `student_id == SWUDK_USERNAME`；**原始 Cookie 仅在内存一次性使用并立即丢弃，绝不落盘或打印**。

### 方案 C：浏览器 DevTools 手动获取 `fighter-auth-token`（`import-token` / `SWUDK_AUTH_TOKEN`）

如果仍需在服务端/Actions 注入令牌或直接导入已有的 `fighter-auth-token`：

1. 在已登录 `https://of.swu.edu.cn/#/...` 的浏览器打开 DevTools，任选一种方式读取令牌：
   - 在 Console 执行：
     ```js
     localStorage.getItem("access_token") || sessionStorage.getItem("access_token")
     ```
   - 或在 Network 面板查看发往 `/gateway/...` 的请求头 `fighter-auth-token`。
2. 始终同时配置 `SWUDK_USERNAME`，再按场景导入或注入：
   - **本机 CLI 写入平台 `TokenStore`**：运行 `swu-checkin import-token`（无回显提示）或 `swu-checkin import-token --stdin`（需设 `SWUDK_USERNAME`）；不需要时运行 `swu-checkin clear-token` 删除。
   - **Windows / macOS 桌面端**：点击**「导入令牌/Cookie…」**保持令牌模式粘贴导入；不需要时点击**「清除临时令牌」**。
   - **环境变量 `SWUDK_AUTH_TOKEN`**：支持 `run`、`probe`、`doctor` 及默认入口（不适用于强制交互的 `setup`），认证优先级为 `SWUDK_AUTH_TOKEN` → 本地 `TokenStore` → `SWUDK_PASSWORD` OAuth 登录；环境变量传入的令牌**不会**写入 `TokenStore`。建议同时保留 `SWUDK_PASSWORD`：令牌过期（HTTP 401/403）时会记录 `"预置认证令牌已失效，回退至账号密码认证"` 并自动回退至本地缓存/账号密码认证；未设置 `SWUDK_PASSWORD`（纯令牌模式）时则直接以状态 `4`（`data_error`，不重试）fail-closed 终止，不弹出交互输入。
   - **GitHub Actions / Linux systemd**：Actions 可在 Repository Secrets 中配置可选 `SWU_TOKEN`（推荐同时保留 `SWU_PASSWORD`，见 [GitHub Actions 指南](../GITHUB_ACTIONS.md)）；systemd 可将 `SWUDK_AUTH_TOKEN` 写入 `0600 root:root` 的 `/etc/swu-checkin/credentials.env`，或使用 `swu-checkin qr-login` / `import-cookie` / `import-token` 写入 `/var/lib/swu-checkin/auth-token-cache`（见 [Linux systemd 部署](../DEPLOYMENT.md)）。

### 安全、约 2 小时有效期与自动清除边界

- **先只读核验**：扫码或导入完成后，CLI 请先执行只读 `swu-checkin probe` 或 `swu-checkin doctor`，桌面端可**留空密码**执行**「只读检测」**、**「检测登录」**与已人工确认的**「手动签到…」**；切勿拿正式签到直接试错。
- **切勿泄露凭据材料**：禁止将 token 或 Cookie 贴入日志、Issue、PR、截图或命令行参数。`qr-login`、`import-cookie`、`import-token`、`clear-token` 均为非正式辅助命令：不支持 `--json` / `--probe`、不获取 `RuntimeLock`、不写 `status.json`、绝不提交打卡、绝不打印敏感令牌或 Cookie。
- **格式与身份绑定严格 fail-closed**：token 超过 512 字符或含空白/控制字符/非 ASCII、Cookie 超过 4096 字节或缺少白名单 CAS 字段，都会在发出敏感请求前直接拒绝；`student_id != SWUDK_USERNAME` 时立即 fail-closed，绝不静默回退。
- **短 TTL 与自动清除提醒**：`of.swu.edu.cn` 签发的 `fighter-auth-token` 服务端 TTL 较短（实测约 **2 小时**），因此扫码 / Cookie / 令牌方案**只适合学校统一认证故障期的应急手动或临时运行，不是长期无人值守方案**；日常自动定时仍应使用账号密码（桌面版「保存账号」与「Windows 每日计划任务」也仍强制要求保存账号密码）。一旦缓存的临时令牌过期（HTTP 401/403），CLI `probe` / `run` 以及桌面端的**「只读检测」**和正式/手动运行均会自动清除过期缓存。

## 安全诊断如何解读

普通 CLI 的业务诊断通常在 stdout；使用 `--json` 时重定向到 stderr。`stage` 与分类一起解释，不能把 `stage=leave` 的 timeout 当成表单已提交。

| 日志分类 | 含义 | 建议 |
| --- | --- | --- |
| `请求超时` / `连接异常` | 当前阶段的传输失败 | 若在 submit，结果可能不明确；先看回查，不立即连跑 |
| `HTTP 503` 等 HTTP 状态 | 当前阶段收到该 HTTP 状态 | 等待恢复；不附异常正文或完整 URL |
| `业务码已返回` | 可分类响应存在 `code/status`，但最终未确认成功 | 原值有意隐藏；不能据此推断具体学校错误，也不能断言该字段本身一定是失败码 |
| `显式失败标志` | 响应给出可识别的失败标志 | 运行只读诊断，不改 payload |
| `缺少明确业务码或成功标志` | 响应不能提供明确业务成功信号 | 以远端回查为准；未确认时失败 |
| `响应结构异常` / `数据结构异常` / `宿舍数据结构异常` | 当前数据不符合受支持结构 | 只报告字段名/类型等结构信息 |
| `JSON 解析异常` / `数据解析异常` | 当前响应无法按预期解析 | 保留阶段与分类，不粘贴正文 |

同一次正式业务调用最多一次**签到提交 POST**。请求异常和可解析的提交响应会走最多 4 次只读回查；提交解析/结构异常也可能直接失败，不保证回查。无论哪种提交结果，都不通过 outer retry 再提交；认证、查询和回查本身的 HTTP POST 不等于签到提交。后续独立调用仍可能重新提交，所以“同一次最多一次”不是跨调用幂等承诺。

业务码可能承载 token、session 或账号标识。即使它看似短数字或普通英文，也不应记录、哈希或部分遮罩。不要为排查问题打开 HTTP 全量抓包或输出原始响应到 Issue。

## probe、doctor 与正式运行结果不同

- `probe` 复用可用 cache，也可能在初始身份校验失败时删除/替换它；不恢复后续业务失效的 cache
- `doctor` 默认 fresh-auth，也支持可选 `SWUDK_AUTH_TOKEN`，但不读写 cache，检查全部只读接口；没有今日任务或有效请假也可通过接口检查
- 正式运行可对提交前业务阶段失效的 cached session 做一次受限恢复，并按允许类型重试
- 正式 CLI/桌面运行受共享锁保护；probe/doctor 不受该锁影响

probe 返回 `[6] 检测到待签到任务（未提交）` 只是检测结果。`[5] 请假期间无需签到` 或 `[2] 已签到` 会提前结束，不代表本次检查了所有后续宿舍字段。需要完整诊断时使用 `doctor`。

## “已有签到任务正在运行，本次跳过。”

另一个正式 CLI 或桌面调用已占用同一路径的锁。当前 CLI 在读取凭据、访问学校和写状态之前退出 `0`，stderr 输出该固定消息，stdout 为空；`run --json` 也没有 JSON。这个 no-op 不代表本次签到成功。等待原任务完成后读取状态；不要删除正在使用的锁文件。

systemd 使用 `/var/lib/swu-checkin/checkin.lock`；普通 POSIX CLI 使用 `$XDG_RUNTIME_DIR/swu-checkin.lock` 或临时目录中带 uid 的路径；Windows 默认 `%LOCALAPPDATA%\SWUCheckin\checkin.lock`。`SWUDK_LOCK_FILE` 必须为绝对路径。想协调多个入口时应使用同一锁路径，跨机器或不同锁路径不能互斥。

“无法安全获取签到运行锁，本次未执行。”表示锁路径/权限等本地保护无法成立，退出 `1` 且无业务 JSON。检查目录权限、相对路径、符号链接等，不要绕过锁。桌面冲突呈现方式与 CLI 不同，桌面定时入口异常退出 `1`。

## `run --json` 没有输出，或退出 0 却没签到

先区分锁占用 no-op、锁错误和业务结果。显式 `run` 被 `SWUDK_PROBE_ONLY=1` 阻止时退出 `2`；无子命令兼容入口在相同变量下运行 probe。参数错误也退出 `2`，没有结果文档。`--json` 不会禁止交互，缺少凭据仍会等待输入。

JSON 中 `code` 与进程退出码是不同概念；code 2 的英文名称为 `already_checked_in`。不要用 `tail -1` 猜结果。完整字段与例外见 [CLI 参考](cli-reference.md)。

## status 没有状态或与本次结果不同

普通本地 CLI run 默认不记录状态；设置 `SWUDK_STATUS_FILE` 后才记录。`status --file PATH` 优先于环境变量；无两者时查询 `/var/lib/swu-checkin/status.json`。Windows 桌面正式结果在 `%LOCALAPPDATA%\SWUCheckin\status.json`，macOS 桌面则在 `~/Library/Application Support/SWUCheckin/status.json`，均不采用 CLI 的状态路径覆盖。Android 客户端不写这两种桌面状态文件，需在客户端重新查询学校端结果。

`status` 只读文件，不发网络请求。文件按上海日期保存最近最多 10 条正式调用，内部重试不是独立记录；聚合“成功”表示保存的这些记录中曾出现成功终态，不一定是最近一次。缺失文件退出 `0`，损坏/不可读退出 `1`；日期会原样显示，不会自动过滤或刷新旧日期。

本地保存失败不会改变已经返回的远端结果；CLI/桌面会给出安全提示。不要因磁盘、权限或坏状态文件导致的警告盲目重复签到。桌面定时另有 `desktop-last-run.json` 保存最近一次非敏感结果，包括 probe；它不等同于正式状态文件。

## GitHub Actions 延迟

GitHub cron 不保证准点。先查看 workflow 的实际开始时间，不要把排队延迟当成脚本未触发；仓库现有 workflow 的手动触发也会执行正式签到，并没有 probe 模式；具体触发与通知规则见 [GitHub Actions 指南](../GITHUB_ACTIONS.md)。严格时间窗口应选择合适的常在线运行环境，任何部署仍受网络和学校服务影响。

当前 workflow 已修复“成功业务 JSON 配合非零退出码仍显示正常”的判定边界。只有执行 step 成功、CLI 退出 `0` 且结构校验后的正式业务码为 `1`、`2` 或 `5`，才跳过异常通知并让最终检查通过。任何一项不成立，均按异常处理；邮件缺少配置或发送失败不会改写签到的失败结论。旧 v2.0.0 tag 未包含 [PR #42](https://github.com/Maximora-byte/swu-checkin/pull/42)，升级 fork 时应同步完整 workflow 与源码，而不是只拷贝 JSON 解析器。

## Telegram 汇总失败或超时

新版通知器直接访问 Telegram Bot API。检查 root 私有配置中的原生目标、机器人 token、服务器 HTTPS 出站及 DNS。邮件渠道检查 SMTP/TLS 配置。

- `stage=config` 表示配置检查失败。迁移 OpenClaw 旧配置需补充机器人 token，见 [部署说明](../DEPLOYMENT.md#5-可选-telegram-汇总)。
- `stage=guard reason=state_error` 表示专属状态目录不可用，核对同一版本的 unit、动态用户与 `StateDirectory`。保持专属目录为 `0700`。
- `stage=guard reason=attempt_exists` 表示已有当天发送尝试，升级首次正式运行也会将当天旧标记迁入隔离。请先核实收件端，不要盲删记录重试。
- `stage=spawn` 表示发送子进程启动失败。非零退出、信号、超时或清理失败则报告 `outcome=unknown_after_send`。默认总发送时限为 120 秒，systemd 服务启动上限为 210 秒。
- `stage=state reason=marker_error` 表示写完成标记失败，已有 attempt 继续阻止重复发送。dry-run 不联网且不消耗当天机会。

通知器从验证过的状态码生成固定文案。子进程的原始输出不进入日志。判断服务终态须等待完整的 oneshot job；systemd 使用 `KillMode=control-group` 和 3 秒停止预算清理剩余进程。平台接受、服务完成、收件人看到通知分别需要相应证据。

## Windows 任务：Desktop 与旧版 Daily

图形桌面版任务叫 `SWUCheckin-Desktop`，旧 PowerShell 安装方案叫 `SWUCheckin-Daily`。查看对应任务，而不是只查旧名：

```powershell
Get-ScheduledTask -TaskName "SWUCheckin-Desktop"
Get-ScheduledTaskInfo -TaskName "SWUCheckin-Desktop"
# 仅在排查旧版安装或冲突时查询：
Get-ScheduledTask -TaskName "SWUCheckin-Daily"
```

确认当前用户、运行程序路径、任务模式和下次触发时间。用户需已登录，电脑需开机联网；睡眠/关机不保证执行。开启桌面定时前如检测到旧 Daily 任务，应按提示核对并移除旧任务登记、保留账号配置，避免两套定时同时运行；程序不会擅自迁移或删除旧任务。

### “无法确认计划任务状态” / “计划任务最终状态无法确认”

这表示未知，不能解释为任务已不存在或已关闭。当前实现通过 Task Scheduler COM 查询精确根任务，仅在 `GetTask` 明确返回文件不存在时认定缺失；访问拒绝、调度服务/COM 故障、超时、额外 stderr 或无法识别的结果都保守失败。它不解析本地化错误文本来猜测“未安装”。

创建/删除任务失败后还要核实任务与本地配置；无法确认最终状态时，定时控件停留未知并禁用。请：

1. 在 Windows“任务计划程序”检查精确任务名和实际启用状态；不确定时不要以为自动模式已停用
2. 检查当前用户权限、Task Scheduler 服务、PowerShell/COM 可用性，以及本地配置是否损坏
3. 核实期望状态后重新打开应用，触发只读本地查询；不要连续点创建/删除或通过删配置文件伪装关闭
4. 若仍未知，报告版本、Windows 版本、查询/启停哪个步骤失败和固定错误提示，勿附凭据或完整任务/配置转储

当前离线测试与 Windows CI 覆盖了相应分支，但不能保证所有 Windows 权限、语言、账户或环境都不会误报。部署和验收边界见 [Windows 桌面版](windows-desktop.md) 与 [旧版 Windows CLI](windows.md)。

## 安全提交 Issue

Issue 至少包含版本或 commit SHA、系统与 Python 版本、部署方式、业务状态码、exit code、命令模式、稳定复现步骤，以及固定阶段、字段名/类型、HTTP 状态或异常类型等脱敏信息。

提交入口：[Maximora-byte/swu-checkin/issues](https://github.com/Maximora-byte/swu-checkin/issues)。

## macOS 预览与钥匙串

- 启动不会读取已存账号；须显式点击“读取已存账号”
- 钥匙串取消、锁定、拒绝或不可用是本地存储状态，不代表学校账号错误；不会回退到明文保存。清除时失败不会宣称已删除
- token 仅在窗口进程内存；正式结果位于 `~/Library/Application Support/SWUCheckin/status.json`
- 没有后台任务、开机自启或自动签到；`--scheduled` 不受支持
- 未签名身份/未公证警告不应通过关闭系统保护绕过；具体系统与架构、CI artifact、官方安全链接见 [macOS 桌面指南](macos-desktop.md)

## Android 手动客户端

- 仅支持 Android 7.0 / API 24 及以上的 arm64-v8a、x86_64；32 位设备没有当前 APK 对应的原生运行库
- 区分当前 1.1.4 / versionCode=10 的持久签名正式包和 `.feasibility` CI debug 验证；1.1.4 可从同包名、同证书的 0.1.2-preview 保持数据覆盖升级，但不是旧 debug 的覆盖升级，debug 中的账号须在正式包重输。版本/包名可在系统应用信息核对，签名和来源看该包报告；不因安装失败删除已有账号或擅自换证书
- 人工输入验证码；账号/验证码界面禁止截图是设计保护，不应关闭保护排障
- 应用启动不联网、不自动读取保存账号。需要显式输入，或点击“读取已保存账号”后查询；查询与只读诊断不会提交签到
- 验证码超时、取消或切到后台后，请重新发起操作获取新的挑战，不复用旧图或旧输入。软键盘遮住按钮时向下滚动；当前修复会为键盘留出空间
- 保存账号由设备 Android Keystore 保护；卸载、应用数据清除、密钥丢失或密文损坏后不能保证恢复。不要复制密文到另一设备，也不要因读取失败转为明文保存
- 只有待签到状态可进入正式确认；必须确认本人在寝且符合规则。提交后结果未知时先查询学校状态，不连续重发
- 历史 debug 本机 63 项/云端 63 项保留，当前正式 APK 须核对发布页中属于自己的验收报告；自动业务测试仍使用合成响应。2026-10-03 已有账号持有人在 0.1.2-preview 真机完成真实只读登录/查询的反馈，显示“今日状态暂无签到任务”；这不等于新包的真实签到验收。实际签到与 16 KB 真机仍未验证，模拟器和对齐检查不能替代实体设备结果

安装、验证码与保存/清除操作见 [Android 客户端指南](android-client.md)。反馈时仅提供 Android 版本、设备型号、应用构建来源、操作步骤和固定错误提示；不要公开账号界面、验证码、学校响应或设备完整日志。

## Telegram 通知未到或超时

以下为历史核对记录，不是当前实现的行为说明；当前诊断与隔离规则见上文 [Telegram 汇总失败或超时](#telegram-汇总失败或超时)。本节记录 2026-10-16 对 Python 2.1.1 源码 `main@6ea33233f939f7367152e5a8570e0dcf2466423c` 的核对；之后应以所用 commit 和修复合并状态为准。

先区分学校签到结果、通知命令结果和收件人实际收到消息。`status.json` 记录签到；当天 `notified-YYYY-MM-DD` 仅说明发送命令曾退出 `0`，不是 Telegram 送达或已读回执。该基线的 dry-run 也可能写标记，不能用正式状态目录试发。

1. 按 [systemd 部署](../DEPLOYMENT.md) 只读查看签到状态、通知 timer 和通知 service 的日志；只保留时间、固定提示和退出码，勿贴原始 OpenClaw stdout/stderr、目标或凭据。
2. 在自己的受保护配置中核对目标、通道、账号和 OpenClaw 可用性；`--sync-notify` 只验证配置语法与目标非空，不验证真实送达。
3. 非零退出、超时或停止阶段等待残留进程都不能单独证明“未送达”，也不能据此归因学校、Telegram 或 OpenClaw 的具体内部问题。先核实收件端，勿删除标记强行补发、连续重启或放宽服务权限。
4. 上述核对基线尚无完整进程组清理和新增白名单诊断。同日核对时，[Issue #56](https://github.com/Maximora-byte/swu-checkin/issues/56) 仍开放，[PR #57](https://github.com/Maximora-byte/swu-checkin/pull/57) 为未合并。后续须重查 PR 状态；离线修复验证或代码合并都不证明生产已升级或根因已查明。
