# GitHub Actions 自动签到（`v3.0.1` Rust 原生版）

GitHub Actions 适合没有长期在线主机的用户，但 scheduled workflow **不保证准点**。公共 runner 可能延迟数分钟到数十分钟；时间窗口严格时请使用 [Linux systemd 部署](DEPLOYMENT.md) 或 [Windows 桌面版](docs/windows-desktop.md)。也可参考 [AI Agent 辅助部署指南](docs/agent-deployment.md) 让 Agent 协助核对仓库配置。

本指南适用于 [Maximora-byte/swu-checkin](https://github.com/Maximora-byte/swu-checkin) 的 [`.github/workflows/checkin.yml`](.github/workflows/checkin.yml)（**`v3.0.1`**）。它会在 `ubuntu-24.04` Runner 上自动下载经过双重 `SHA-256` 校验的 Linux `x86_64` Rust CLI（默认 `with-ocr`），**无需在 Runner 中安装 Python、`uv` 或 pip 依赖**。它执行正式签到，请勿把真实凭据写进 YAML。

## 工作方式

- 每天北京时间 21:10、21:29、21:45 各触发一次（UTC `13:10`、`13:29`、`13:45`）；
- 支持 `workflow_dispatch` 手动触发（可选指定 `release_tag` 默认 `v3.0.1`，与 `variant` 默认 `with-ocr` / 可选 `no-ocr`）；
- 单个 workflow 可通过 matrix 并行处理多个账号；
- 下载来源默认为 `Maximora-byte/swu-checkin`（可通过仓库变量 `SWU_RUST_CLI_REPO` / `SWU_RUST_CLI_TAG` 覆盖），下载后校验外层与解压内层全量 `SHA256SUMS.txt`；
- Rust CLI 执行 `swu-checkin run --json` 输出 schema v1 JSON，由自带 `swu-checkin actions-result` 严格校验后才判断成功；
- 仅执行 step 成功、CLI 退出码为 0、有效 JSON 状态为 `1 / 2 / 5` 三者同时成立，才视为正常终态；其余组合进入失败/邮件通知路径。

每个账号 job 最长运行 15 分钟，瞬时可重试错误最多尝试 3 次；基础等待为 8/16 秒并叠加 0–25% 随机抖动（实际约 8–10 秒、16–20 秒）。Actions 运行锁不协调其他 runner 或其他主机，避免多种自动方式同时调度同一账号。

## 1. Fork 并启用 workflow

1. Fork [Maximora-byte/swu-checkin](https://github.com/Maximora-byte/swu-checkin) 到自己的账号；
2. 打开 fork 的 **Actions** 页面；
3. 如果 GitHub 显示 workflow 被禁用，点击 **I understand my workflows, go ahead and enable them**；
4. 在 **自动签到** workflow 页面确认存在 **Run workflow**。

定时任务只从 fork 的默认分支运行。更新 fork 时确认 `.github/workflows/checkin.yml` 来自已审阅的稳定版本。

## 2. 配置单账号 Secrets

进入 fork：**Settings → Secrets and variables → Actions → New repository secret**。

| Secret | 必填 | 内容 |
| --- | :---: | --- |
| `SWU_USERNAME` | 是 | 校园网账号/学号（任何模式均必填，客户端会强制校验返回学号一致） |
| `SWU_PASSWORD` | 条件必填 | 校园网密码（与 `SWU_TOKEN` 至少配置其一；建议始终保留） |
| `SWU_TOKEN` | 可选 | 预置 `fighter-auth-token`（映射为 `SWUDK_AUTH_TOKEN`），用于学校 OAuth 故障期间的临时应急 |

workflow 的配置检查接受以下三种组合：

- `SWU_USERNAME` + `SWU_PASSWORD`（常规无人值守模式）
- `SWU_USERNAME` + `SWU_TOKEN`（纯令牌临时模式）
- `SWU_USERNAME` + `SWU_PASSWORD` + `SWU_TOKEN`（**故障应急期间推荐**）

同时配置三者时优先校验 `SWU_TOKEN`；若令牌过期（HTTP 401/403），自动回退至账号密码认证；纯令牌模式下令牌过期直接以状态 `4`（`data_error`，不重试）fail-closed 失败。不要把敏感值写进 Variables、workflow、Issue 或日志。

## 3. 首次手动验证

在 **Actions → 自动签到 → Run workflow** 手动运行一次（`release_tag: v3.0.1`，`variant: with-ocr`）。打开对应账号 job，确认：

- `下载并校验 Rust CLI 发行包` 外层与内层 `SHA256SUMS.txt` 全项通过；
- 最终输出有效 schema v1 JSON，状态码和 CLI exit code 一致；
- 日志没有任何账号值、密码、token 或完整认证回调。

手动运行会执行正式签到，不是 probe。只想只读验证请按 [快速上手](docs/quickstart.md) 执行 `swu-checkin probe`。

## 4. 多账号

编辑 fork 的 `.github/workflows/checkin.yml` 中 `matrix.account`：

```yaml
matrix:
  account:
    - name: "账号1"
      username_secret: SWU_USERNAME
      password_secret: SWU_PASSWORD
      token_secret: SWU_TOKEN
    # - name: "账号2"
    #   username_secret: SWU_USERNAME_2
    #   password_secret: SWU_PASSWORD_2
    #   token_secret: SWU_TOKEN_2
```

`name` 仅用于日志显示，不要填学号或真实姓名。`fail-fast: false` 确保账号间互不影响。

## 5. 可选邮件通知

添加以下 5 个 Secrets（缺失会明确 warning 并跳过，不影响签到状态判断）：

| Secret | 说明 |
| --- | --- |
| `MAIL_SERVER` | SMTP 主机，例如 `smtp.qq.com` / `smtp.gmail.com` / `smtp.163.com` |
| `MAIL_PORT` | SMTP 端口，例如 `587` 或 `465` |
| `MAIL_USERNAME` | 发件邮箱账号 |
| `MAIL_PASSWORD` | SMTP 授权码或应用密码 |
| `NOTIFY_EMAIL` | 接收地址 |

## 6. JSON 输出、校验与停用

- “执行签到” step 使用 `continue-on-error: true`，先以 `"$SWU_CLI_BIN" run --json > checkin_result.json` 保存结果与退出码，再调用 `"$SWU_CLI_BIN" actions-result checkin_result.json "$GITHUB_OUTPUT"` 校验 `schema_version == 1`、`mode == "checkin"`、固定字段集合及类型；
- “汇总签到执行结果”要求 step `outcome == success`、CLI `exit_code == 0` 且状态码为 `1 / 2 / 5` 才记成功；邮件送达不会掩盖签到失败；
- 停用方法：**Actions → 自动签到 → Disable workflow**。

遇到 `CONFIG_ERROR` / 状态 `3` / 状态 `4` / `cron` 延迟排查见 [故障排查](docs/troubleshooting.md)，问题反馈请附版本号、状态码与脱敏结构信息提交至 [Issues](https://github.com/Maximora-byte/swu-checkin/issues)。
