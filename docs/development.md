# 开发、CI 与发布

本页面向本仓库的贡献者与维护者，说明当前 `main` 的代码边界、可执行检查与交付渠道。使用说明从 [文档中心](README.md) 开始；提交要求见 [贡献指南](../CONTRIBUTING.md)。所有验证示例均应使用自己审阅过的代码，不要把真实凭据注入构建、单元测试或 PR 工作流。

## 1. 版本与分发边界

当前源码面向 [`v2.4.1`](https://github.com/Maximora-byte/swu-checkin/releases/tag/v2.4.1)，开发者为 MatchAll。Python/Windows 版本 2.4.1，Android 1.1.4 / code8；macOS 15 两架构继续为预览。见 [本次说明](releases/v2.4.1.md)。实际最新公开版以 [Latest Release](https://github.com/Maximora-byte/swu-checkin/releases/latest) 为准，版本 PR、tag 和草稿均不代表已经公开。

- pyproject.toml、包内 __version__ 与 uv.lock 的项目版本同步为 2.4.1；Android 独立版本为 1.1.4 / code8。
- Windows 安装器 Publisher、冻结 EXE 公司信息和桌面窗口，Android 使用说明/清单和包内来源，以及 macOS 应用信息均显示 MatchAll。
- 原始 LICENSE、第三方许可、仓库地址、应用 ID 和持久签名不因开发者显示名变更而重写。
- Windows 仍未获得 Authenticode 签名，macOS 未公证且保留 preview；支持边界按平台指南说明。

GitHub Release 资产、临时 Actions artifact 和源码 checkout 是不同交付物。不要用历史资产或旧 commit 的绿色结果证明当前源码可交付；后续版本必须选择新的 tag，协调版本、对应构建和发布门槛。Windows、macOS、Android 的具体边界分别见[桌面版指南](windows-desktop.md)、[macOS 指南](macos-desktop.md)和 [Android 指南](android-client.md)。

## 2. 代码结构

| 目录/模块 | 主要职责 |
| --- | --- |
| [`src/swu_checkin/cli.py`](../src/swu_checkin/cli.py) | 参数、交互、JSON stdout、退出码与本地状态展示 |
| [`service.py`](../src/swu_checkin/service.py) | probe/正式流程编排、有限重试、缓存会话恢复、提交后的服务端确认 |
| [`auth.py`](../src/swu_checkin/auth.py)、[`oauth_flow.py`](../src/swu_checkin/oauth_flow.py) | 认证与可信 OAuth/CAS 跳转验证 |
| [`client.py`](../src/swu_checkin/client.py)、[`api_models.py`](../src/swu_checkin/api_models.py) | HTTP 接口与学校响应结构校验 |
| [`models.py`](../src/swu_checkin/models.py)、[`status.py`](../src/swu_checkin/status.py) | schema v1 JSON、固定状态名称/消息与模式对应关系 |
| [`formal_execution.py`](../src/swu_checkin/formal_execution.py)、[`runtime_lock.py`](../src/swu_checkin/runtime_lock.py) | CLI 与桌面正式签到共享的跨进程锁边界 |
| [`token_store.py`](../src/swu_checkin/token_store.py)、[`storage.py`](../src/swu_checkin/storage.py) | 受限认证缓存与非敏感运行状态，二者不能混为一谈 |
| [`desktop.py`](../src/swu_checkin/desktop.py)、[`desktop_operations.py`](../src/swu_checkin/desktop_operations.py)、[`desktop_errors.py`](../src/swu_checkin/desktop_errors.py) | 中文 GUI、共享只读/正式运行入口与固定安全错误文案 |
| [`desktop_backend.py`](../src/swu_checkin/desktop_backend.py)、[`macos_backend.py`](../src/swu_checkin/macos_backend.py) | Windows DPAPI/计划任务与 macOS 显式 Keychain 操作 |
| [`actions_result.py`](../src/swu_checkin/actions_result.py)、[`notify.py`](../src/swu_checkin/notify.py) | Actions JSON 适配、可选 OpenClaw Telegram 日汇总 |
| [`deploy/`](../deploy/) | Linux units、凭据录入器、Unix 权限验证 |
| [`scripts/windows/`](../scripts/windows/)、[`packaging/windows/`](../packaging/windows/) | 旧式 Python 部署脚本、桌面冻结构建与 Inno Setup 安装包 |
| [`scripts/macos/`](../scripts/macos/)、[`packaging/macos/`](../packaging/macos/) | 原生 `.app` 预览构建、架构与离线 GUI/OCR 检查 |
| [`android/`](../android/)、[`scripts/android/`](../scripts/android/) | Compose 手动客户端、Keystore、图片验证码桥接与精确 APK 设备验证 |
| [`scripts/release/`](../scripts/release/)、[`tests/`](../tests/) | 归档/版本校验、同源原生资产暂存、单元/集成与安全回归测试 |
| [`packaging/license_inventory.py`](../packaging/license_inventory.py) | 桌面 Python/Tcl/Tk 与依赖/包内版权原文的逐文件许可清单 |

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

从仓库根目录运行。CI 使用 uv **0.12.15** 和 Python **3.13**；桌面构建脚本会强制检查 uv 版本。安装 Python/依赖可能联网，但下面的测试不应登录学校账号或提交签到。

```bash
uv python install 3.13
uv sync --locked --all-groups --python 3.13
uv run --locked pytest -q
uv run --locked ruff check .
uv run --locked ruff format --check .
uv run --locked mypy src/swu_checkin
uv lock --check
```

`--locked` 在项目与锁文件不一致时失败，不会替你更新依赖。变更依赖应作为单独、可审查的修改同时更新 `pyproject.toml` 和 `uv.lock`。不要为了通过文档或功能 PR 顺便升级生产依赖。

无网络业务 smoke 入口：

```bash
uv run --locked swu-checkin --help
uv run --locked swu-checkin status --help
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
| `linux-quality`（Ubuntu 24.04） | 全部 pytest（复用同一轮测试生成 coverage）、一次 Codecov OIDC 上传、Ruff lint/format、mypy、PowerShell 基础检查、actionlint、systemd unit 校验、真实 Unix DAC 检查与锁定生产依赖审计 |
| `windows-quality`（windows-latest） | PowerShell 5.1/7 集成检查；locked 非 editable 安装后临时隐藏源码，验证安装后的 CLI 可用；Windows 跨进程锁、Python ctypes DPAPI smoke 与显式 Git for Windows Bash 的 Actions 分支回归 |
| `package-quality`（Ubuntu 24.04） | 构建 wheel/sdist、检查归档内容，并分别在干净环境安装和验证版本/CLI |
| `quality` | `always()` 汇总；要求 `changes` 成功。图片路径要求 `preview-quality` 成功且三组常规 job 均跳过；常规路径要求 Linux、Windows、package 全部成功 |

`quality` **不包含** Windows desktop、macOS desktop preview 或 Android feasibility 的构建/设备 job。普通 Markdown PR 运行常规三组检查；是否触发原生平台验证由 `release.yml` 的路径规则统一决定。三份原生工作流仅支持手动和可复用调用，不再各自重复触发 PR。具体是否要求某个 check 由仓库分支规则决定，不要仅凭工作流名称推断分支保护配置。

## 5. Python 打包与 Release

本地打包验证只生成与检查文件，不发布：

```bash
uv build
project_version="$(uv run --locked python scripts/release/verify_release_tag.py)"
uv run --locked python scripts/release/verify_artifacts.py \
  --expected-version "$project_version"
```

确保 `dist/` 顶层没有旧版本的 wheel/sdist；校验器要求恰好各一个，也可用 `--dist` 指定产物目录。不要盲目清空包含需要保留文件的目录。

[`verify_artifacts.py`](../scripts/release/verify_artifacts.py) 拒绝危险归档路径和已列出的私密文件/目录，分别安装 wheel 与 sdist，执行 `--help`、`status --help` 并核对项目/分发包版本。干净安装通过 `uv pip install` 解析分发包依赖，可能联网；这项检查证明包可安装，不等同于部署时按 `uv.lock` 安装，也不是完整敏感内容扫描。

归档路径现在独立解析 POSIX/Windows 语义，拒绝绝对路径、盘符/UNC、反斜杠、ADS、控制字符、遍历、Windows 尾随点/空格别名及重复路径；wheel 符号链接和 sdist 链接/特殊文件也会失败。Windows 本机 `/absolute/path` 既有缺陷已经修复；v2.1.0 准备阶段的定向回归曾有 70 项通过；该阶段 [CI 37031346637](https://github.com/Maximora-byte/swu-checkin/actions/runs/37031346637) 为 1218 passed / 1 skipped。之前 31 passed / 1 failed 保留为历史记录，不能将新结果倒写成旧包已经通过。

[`release.yml`](../.github/workflows/release.yml) 支持路径过滤 PR、手动 `workflow_dispatch` 和 `v*` tag push。PR/手动运行只生成可审核材料，tag 才可能发布：

1. `release-build-verify` 使用只读仓库权限，检出精确 `github.sha`（PR 为临时 merge-test commit）；校验三段数字版本和 `docs/releases/v<version>.md`。tag 运行另须验证版本精确匹配、tag commit 已在 `origin/main`
2. 安装 locked 开发环境，运行完整 pytest、Ruff、mypy、锁文件检查与生产依赖审计，再分别安装 wheel/sdist 验证；记录 `SOURCE-INFO.json`
3. 同一精确 SHA 通过 `workflow_call(ref)` 调用 Windows、macOS 两架构和 Android 三组模拟器验证；不注入学校账号或发行签名秘密
4. `release-stage-assets` 等待上述全部成功，核对 wheel/sdist 实际元数据、原生包内外版本/来源、producer SHA、项目许可 与逐项许可哈希；拒绝脏来源、旧包重命名、不完整许可和错误预览签名声明
5. 生成保留 14 天的 `release-staged-<SHA>`：六个用户包、各平台来源/许可清单、`ASSET-MANIFEST.json`、LICENSE、固定发行说明和整体 `SHA256SUMS.txt`
6. 仅 tag push 的 `release-publish` 取得 `contents: write`；它不 checkout 或执行项目代码，仅下载同一次 run 的暂存集，复核最终哈希/数量。prerelease 创建非 latest 预发布；stable 创建非 latest 草稿，待维护者加入持久签名 Android 包和报告、复核后公开。已有同名 Release 拒绝覆盖；不上传 PyPI

自动暂存的六个用户包是 Python wheel/sdist、Windows x64 Setup/Portable、macOS 15 arm64/x86_64 preview ZIP；Actions 外层 artifact ZIP 不作为用户安装包。Android CI 使用临时 debug 证书，只证明对应包的运行，不公开为 Release APK。本机持久签名 APK、公开证书、来源与许可/验收报告单独准备；公开前仍需完成该资产的审核和签名保管。历史 v2.1.0 [预检 37031347112](https://github.com/Maximora-byte/swu-checkin/actions/runs/37031347112) 已完成全部平台构建、三组 debug 运行验证和 17 文件暂存；六个实际用户包也已独立下载复核。当时的持久签名候选 APK 另通过 60 项生产模拟器验收。该历史包的来源、哈希、失败和边界见 [v2.1.0 发布准备](releases/release-readiness.md)及 [验收清单](releases/v2.1.0-acceptance.json)；这些通过数不能用于证明当前 v2.4.1 发行包。

本轮使用数字 2.4.1 配合配置 channel="stable"；Android 使用 versionName=1.1.4 / versionCode=10。stable tag 自动建立草稿，待同源持久签名 Android APK 和逐项验收加入并核对后公开、设为 latest；prerelease 仍明确非 latest。Android CI debug 不作为公开 APK。历史 tag/资产不移动，最终包须按所选 main/tag commit 构建，不能仅凭源码树相同改写来源。

Android 已新增项目、Chaquopy、Python 和依赖的版权原文与许可清单，APK 检查器要求内嵌原文/hash 完整；桌面构建同样收集实际 CPython、Tcl/Tk、依赖和包内 vendor 的材料。每次最终包仍须执行实际检查，源码有原文不能代替包内完整性验证。旧 debug APK 的许可缺失仍按历史记录保留，不能因源码补齐后把旧包直接公开。

Release 自身不会重跑普通 CI 的所有平台/systemd/DAC/漏洞审计 job。发布前仍需确认目标 commit 的普通 CI 与适用平台验证；tag 匹配和祖先检查不能替代这些证据。版本变更需保持 `pyproject.toml`、`src/swu_checkin/__init__.py` 与锁文件一致；不要移动已发布 tag 或用同名版本重新包装不同内容。

## 6. Windows desktop 构建与验收

[`windows-desktop.yml`](../.github/workflows/windows-desktop.yml) 保留两个入口：

- `workflow_dispatch` 手动选择 revision，默认检出该次 `github.sha`
- `workflow_call(ref)` 由 Release 预检传入精确 SHA，artifact 名与实际 HEAD 对齐

PR 统一由 `release.yml` 的路径规则触发全部原生预检，不在三个原生工作流中重复声明 `pull_request`。当前预检覆盖源码、测试、packaging、平台/发行脚本、Android、`docs/releases/**`、`docs/macos-desktop.md`、版本/锁文件、LICENSE 和相关原生/Release workflow，并排除五个白名单预览 PNG。普通 README、部署指南等 Markdown 修改不会单独触发这组预检；发行说明或 macOS 指南修改会。精确规则以 [release.yml](../.github/workflows/release.yml) 为准。

普通 `main` push 不会直接构建原生包，也不会自动发布桌面 Release；发行只由满足门禁的 tag push 进入发布流程。

构建运行在 `windows-2022`，使用官方 Python 3.13.15 x64（含 Tcl/Tk）、uv 0.12.15、校验固定 SHA256 的 Inno Setup 6.7.3。`build.ps1` 建立独立构建环境，安装 locked 生产依赖与精确版本的构建工具，执行只读原生任务查询、冻结 EXE 离线自测，输出 onedir 应用、当前用户安装包、包含相同 onedir 的 Portable ZIP、来源元数据和 SHA256 清单。Portable ZIP 自带说明、许可和 payload 校验清单，需独立验证解压后的应用。

随后 `verify-install.ps1` 仅在一次性 GitHub-hosted Windows runner 运行，先注册/查询/删除一个无害的合成计划任务，再验证隔离安装、无参数 GUI 启动/关闭/重开、离线自测及卸载清理。Portable smoke 另外验证解压到带空格/非 ASCII 路径、启动器等待退出码、原生任务查询和离线依赖。不会输入学校账号、注册实际签到任务或执行真实签到。构建/安装验证是主机集成测试，会安装程序和写临时文件，不能在生产用户电脑上当普通单元测试运行。

成功后分别上传 `swu-checkin-windows-x64-<commit SHA>` 与 `swu-checkin-windows-portable-x64-<commit SHA>` 两个 Actions artifact，保留 **14 天**；前者为安装包/onedir/证据，后者为可独立下载的 Portable ZIP 与校验值。其中安装包和 EXE 未签名，哈希与来源信息用于核对构建，不是数字签名或可信发布证明。artifact 不存在或已过期时，选择已审阅 revision 重建，不要假设 Releases 有相同安装包。

完整产物说明、构建命令与尚未完成的标准用户验收见 [桌面版指南](windows-desktop.md)。不要为运行未签名构建而关闭系统防护或绕过安全警告，也不要把学校真实签到作为发布验收步骤。

## 7. 修改与验证记录

PR 描述应区分“已通过”“平台跳过”“因环境无法运行”和“未执行”，并记录 commit 与工作流 run。不要硬编码测试数量或把历史构建的绿色结果当成本次 revision 的验证。

文档改动至少检查仓库内相对链接、命令与当前参数、稳定 tag/`main` 的差异、只读/正式模式说明以及敏感示例。跨平台安装、任务注册、卸载、权限或发布流程改动应执行对应平台验证，并保留安全失败路径测试；不要只测成功路径。

## 8. Android 手动客户端验证

Android 已有[手动客户端](android-client.md)，使用 Compose、Chaquopy 17/Python 3.13，共享原始 OAuth/CAS、身份与任务校验和提交回查。单账号、人工验证码、显式 Keystore 保存、查询/只读诊断和确认后的单次签到均有 UI；不提供 OCR、GPS 或后台自动签到。历史[可行性验证](android-feasibility.md)只描述环境诊断基线，不代表当前客户端。

[`android-feasibility.yml`](../.github/workflows/android-feasibility.yml) 名称保留历史命名，实际构建当前客户端 debug APK、测试包和 lint，以同一组包在 API 24/4 KB、API 35/4 KB、API 35/16 KB 模拟器执行每行十项 × 三安装状态。支持手动运行和发布预检的 `workflow_call(ref)`；PR 的路径过滤与调用统一由 `release.yml` 负责。artifact 保留 14 天，不会自动公开 APK。

持久签名候选用 `scripts/android/build-signed-preview.ps1 -IncludeTests` 构建 release APK 与相同证书的 release 测试包。`verify_signed_apk.py` 核对正式包名、版本、非 debuggable、证书、版权材料以及所有 ELF/ZIP 的 16 KB 对齐。`verify_release_device.py` 仅接受一次性模拟器和未安装正式包名的环境；每行九项生产包测试 × 首装/覆盖/清数据，加合成账号保存/覆盖后读取两项共 29，验证同版本持久证书重装。跨进程第二进程测试仅在 debug 变体，不向生产包引入测试服务。命令、密钥保管与迁移限制见 [Android 指南](android-client.md)。

设备验收必须记录真实 API、ABI、`getpagesize()`、源码 commit 与 APK SHA256，并逐一验证规定的 instrumentation 测试身份；首次安装、替换安装和清除本应用数据后的冷启动都需完成。测试会操作/安装/卸载本应用，仅可在授权的测试设备上运行；发现已有加密账号或无法可靠判断时，验证器拒绝破坏式安装流程。业务链测试使用合成账号和传输数据，公网站点 HTTPS 验证不访问学校，不应把这类通过结果写成真实 SWU 登录成功。

历史 0.1.0 debug、0.1.1/0.1.2 生产候选保留各自的包哈希、通过数与失败记录，不用于证明新的 1.1.4 APK。最终版本按自己的来源和字节记录验收；用户真实只读查询反馈另行注明，实际签到、16 KB 真机、旧 debug 账号自动迁移和另一个物理电脑恢复仍未验证。

## 9. macOS 桌面预览验证

[macOS 指南](macos-desktop.md) 说明原生 arm64/x86_64 CI、Keychain 合成测试、冻结 GUI/OCR smoke 和未公证交付限制。共享 `desktop_operations.py` 负责正式/只读服务调用与运行锁；`desktop_backend.py` 保留 Windows DPAPI/Task Scheduler，`macos_backend.py` 提供内存 token 与显式 Keychain 操作。macOS 不注册后台任务，`--scheduled` 明确拒绝执行；无参数启动 GUI 不读取钥匙串或访问学校。

[`macos-desktop.yml`](../.github/workflows/macos-desktop.yml) 分别在 `macos-15` arm64 和 `macos-15-intel` x86_64 上构建，并检查全部 pytest、生产依赖审计、合成 Keychain 写/读/删、冻结 GUI/OCR 与来源元数据。支持手动运行与精确 SHA 的 `workflow_call(ref)`；PR 由 `release.yml` 路径规则统一调用，不是普通 `quality` 的一部分。新增实际 CPython/Tcl/Tk 与 vendor 许可原文/hash，ZIP 文件名带项目版本；版权与来源资源在签名前冻结，签名后不修改 `.app`。两个架构须分别成功，artifact 保留 14 天，经发布预检审核后才可进入六包暂存集。ad-hoc 签名不等于 Developer ID 或 Apple 公证，CI smoke 不等于干净标准用户 Mac 的 Gatekeeper 验收。
