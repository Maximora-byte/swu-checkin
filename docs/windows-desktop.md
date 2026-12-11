# Windows 桌面版

Windows x64 桌面版由 MatchAll 维护，项目当前正式版本 **3.1.1**；安装器与免安装 ZIP 见 [v3.1.1](https://github.com/Maximora-byte/swu-checkin/releases/tag/v3.1.1)。桌面端自 `3.0.0` 起已切换为纯 Rust + Slint `1.16.1` 原生应用，内置 `ddddocr 1.6.1` 模型与 ONNX Runtime `1.23.2` 动态库，无需 Python、uv 或 Tcl/Tk 环境，安装器默认仅为当前用户安装。Windows 包尚未获得 Authenticode 签名，干净 Windows 10/11 实机覆盖有限；不要把云端构建和 GUI smoke 当作所有用户环境保证。见 [v3.1.1 版本说明](releases/v3.1.1.md)。

历史里程碑参考：Python 基线阶段（`2.4.1`）及 Rust `PR #104` / `rust-v2.4.1-pre.1` 阶段已完成 `windows-desktop-rust.yml` 的 Inno Setup / Portable 构建、`--self-test`、计划任务冒烟、隔离安装/卸载及从 Python `v2.4.1` 原地升级校验。每个记录只证明对应源码 commit 的检查结果，不构成学校认证、Windows 10/11 全面支持或未来候选 tag 资产的保证。

免安装使用可选择完整应用 ZIP，见 [Windows 免安装指南](windows-portable.md)。构建输出明确命名的 `SWUCheckin-3.1.1-win-x64-Portable.zip`；安装版行为和用户数据目录不变。

## 面向使用者

安装程序文件为 `SWUCheckin-3.1.1-win-x64-Setup.exe`。从本仓库 Releases 核对资产和 `SHA256SUMS.txt` 后安装，并从开始菜单打开 **SWU Checkin**；开发者显示为 **MatchAll**。无需另装 Python、uv 或 OCR 模型。支持目标为 Windows 10/11 x64，其他架构未验收。GitHub 自动生成的源码 ZIP 不是安装包。

- 默认安装到 `%LOCALAPPDATA%\Programs\SWUCheckin`，仅当前用户可用，无需管理员权限
- 默认打开图形窗口；安装程序不会登录账号、注册计划任务或自动启动程序
- 保留现有账号认证与安全校验。请在自己的设备上输入账号信息，勿向仓库、构建日志或问题报告提交密码、验证码、token、地址或坐标
- 定时运行默认关闭。只读探测与实际打卡是不同模式；启用实际打卡前必须阅读并确认界面的说明
- 本工具使用学校寝室坐标并沿用原有 GPS/范围字段，不测量实际 GPS，不能验证人在宿舍。技术提交成功不证明申报的位置真实；本人不在寝或不符合校方规则时，不应执行正式签到
- 后台入口是 `SWUCheckin.exe --scheduled`，按已确认保存的模式运行。不要在任务参数、快捷方式或命令行传递密码/token
- 计划任务依赖 Windows 用户会话、电脑电源和网络。关机、休眠、退出登录或认证过期均可能导致任务无法运行，不能视为云端托管

升级前关闭窗口；路径保持稳定，避免计划任务引用旧目录。安装不会注册任务；卸载会尝试用系统 `schtasks.exe` 删除本程序自己的 `SWUCheckin-Desktop` 任务，任务不存在时继续卸载，不删除其他任务。建议卸载前先在窗口中关闭任务，并在卸载后检查任务计划程序，尤其是在系统策略阻止删除时。

设置与认证材料保存在 `%LOCALAPPDATA%\SWUCheckin`，桌面卸载默认保留该目录：

- `desktop-credentials.dpapi`：显式保存的账号与密码，整体由当前用户 DPAPI 保护
- `desktop-config.json`：是否启用和 `probe` / `checkin` 模式，不含密码
- `auth-token-cache`：已验证 session（含密码登录及「钉钉扫码登录」「导入令牌/Cookie…」换取的 `fighter-auth-token`）的 DPAPI cache（从不保存原始 Cookie）；只读检测或正式运行会在过期失效时自动清除此缓存
- `status.json`：正式签到的本地结果；`desktop-last-run.json`：最近一次定时检测/签到结果
- `checkin.lock`：与 CLI 共用的正式执行锁，不是签到成功标记

需要彻底清理时，先确认任务已删除、应用已退出，并确认目录中没有仍在使用的脚本部署数据；勿将此目录内容发给他人。

从旧脚本迁移时：若检测到旧 `SWUCheckin-Daily` 任务仍已注册（即使已禁用），桌面版会拒绝启用新任务，以免保留两套调度。先删除旧任务登记，再启用桌面任务；桌面安装与卸载都不会改动旧任务。旧脚本卸载器会递归删除共用的 `%LOCALAPPDATA%\SWUCheckin`，因此若已保存桌面配置，请勿用旧卸载器迁移。详细步骤见 [脚本部署与迁移](windows.md)。

## 第一次使用与计划任务

1. 打开应用只恢复本地凭据、状态与任务登记，不连接学校、不提交签到。初始本地查询在后台进行，尚未确认前显示任务状态未知并禁用调度控件
2. **常规账号密码模式**：输入账号与密码后可先点击“检测登录”或“只读检测”。只有点击“保存账号”才将完整账号和密码写入 DPAPI；只读检测通过不等于已保存，定时任务使用已保存账号和密码，不使用尚未保存的输入框内容
3. **内置应急授权入口（无浏览器依赖，支持留空密码临时操作）**：账号栏内置**「钉钉扫码登录」**、**「导入令牌/Cookie…」**与**「清除临时令牌」**：
   - **「钉钉扫码登录」**：纯 HTTPS 直连 `of.swu.edu.cn` 与钉钉长轮询，在 Slint 窗口内原生绘制锐利二维码并实时反馈扫码/确认状态（受服务端 `state` 生命周期限制，单次有效期 **120 秒**；超时或重扫可点击**「刷新二维码」**重新生成 `state` 和二维码）。
   - **「导入令牌/Cookie…」**：支持在 **`fighter-auth-token`** 与 **浏览器 CAS Cookie**（如 `TGC` / `CASTGC` / `SESSION` / `JSESSIONID`）模式间切换，适配 Safari 或短信/邮箱验证码登录用户；输入框始终遮罩，并在确认、取消或关闭弹窗时立即清空。程序绝不自动读取本机浏览器 Cookie 数据库；Cookie 模式下仅向 `https://of.swu.edu.cn/cas/login` 换取全新令牌并核验学号一致性，原始 Cookie 仅在内存一次性使用并立即丢弃，绝不落盘或打印。
   - **存储与留空密码边界**：校验返回学号与当前输入账号一致后，令牌保存至当前用户 DPAPI 保护的 `auth-token-cache`。导入成功后可**留空密码**执行**「只读检测」**、**「检测登录」**以及已人工确认的**「手动签到…」**（**「保存账号」**与**「Windows 每日计划任务」**仍强制要求保存账号密码）。如需撤销临时会话，可点击**「清除临时令牌」**。
   - **约 2 小时有效期与自动清除**：`fighter-auth-token` 服务端 TTL 较短（实测约 **2 小时**），仅适合统一认证故障期应急手动/临时运行，不是长期无人值守方案，日常自动定时仍应使用账号密码。若缓存的临时令牌过期失效（HTTP 401/403），**「只读检测」**与正式/手动运行会自动清除过期缓存。
4. “手动签到…”每次需要确认本人在寝及规则说明。正式操作使用与 CLI 相同的运行锁；操作进行中禁止重复启动，并提示等待后再关闭窗口
5. 定时任务默认关闭，默认选择只读模式。启用前必须保存完整账号和密码，通过针对已保存账号的只读诊断；选择自动签到时还需单独确认未来自动提交的授权
6. 修改已保存账号或调度模式前先关闭任务，再保存、检测并重新启用。关闭窗口不会停用已经授权的任务

桌面任务名为 `SWUCheckin-Desktop`，使用当前用户的 `InteractiveToken` / `LeastPrivilege`，每天北京时间 21:10、21:29、21:45 触发，要求网络可用，`IgnoreNew` 避免重叠，单次执行上限 15 分钟。`StartWhenAvailable=false`，错过窗口不补跑；电脑开机联网且用户已登录仍不是学校端成功的保证。

任务 XML 以 UTF-16 字节写入，程序路径和身份字段按 XML 转义。查询只把确切的“未找到任务”视为不存在；访问拒绝、Task Scheduler 服务故障或未知输出都视为未知。创建/删除命令结果不明确时，后端最多执行一次额外只读查询来核对结果，不会重试创建或删除；成功路径之后 GUI 还会只读确认显示状态。

出现“无法确认计划任务状态”或“计划任务最终状态无法确认”时，界面不会假装已关闭/已启用，而会锁定调度控件。请在 Windows 任务计划程序核对该任务及本地配置，处理后重开应用，不要连续点开关或重新注册。任务状态与签到结果是不同状态，见 [故障排查](troubleshooting.md)。

`SWUCheckin.exe` 不是无参数自动打卡工具：无参数打开 Slint 原生窗口；入口启用 `windows_subsystem = "windows"` 并在启动 GUI 前短路 `--scheduled`、`--self-test` 和 `--help` / `--version`，定时触发时不会闪出控制台黑框，也没有 `run` / `probe` 子命令。若需本地从源码运行桌面端，可执行 `cargo run --locked -p swu-desktop`，但启用桌面任务要求使用打包好的正式可执行文件（安装版或放在固定本地路径的免安装版），不能从可能移动的开发目录注册。

## 构建环境（开发者）

请使用 Windows x64。从 `v3.0.0` 起默认构建目标为原生 Rust 桌面应用，依赖固定清单验证模型与动态库，不再打包 CPython、Tcl/Tk、PyInstaller、OpenCV 或 NumPy。

1. 安装 Rust 工具链（`rust-version = 1.89` 及以上，推荐当前稳定版，含 `x86_64-pc-windows-msvc` 与 MSVC C++ 生成工具）
2. 安装 Python 3.13 与 uv（用于辅助抽取校验与许可清单核对）
3. 安装 [Inno Setup 官方 6.7.3](https://github.com/jrsoftware/issrc/releases/tag/is-6_7_3)；CI 从该官方 release 下载并校验固定 SHA256 `9c73c3bae7ed48d44112a0f48e66742c00090bdb5bef71d9d3c056c66e97b732`
4. 在此仓库执行：

```powershell
.\scripts\windows\build-rust.ps1
```

脚本不会更改系统执行策略。若设备策略禁止脚本，请遵守设备管理规则，由有权限的开发者构建。

构建脚本会从锁定清单（`packaging/rust/ort-manifest.json`、`packaging/rust/ocr-manifest.json`）拉取或读取本地缓存的 Microsoft.ML.OnnxRuntime `1.23.2`（`onnxruntime.dll`）与 `ddddocr 1.6.1`（`common_old.onnx` + `charset.json`），核对逐文件 SHA-256 与字节长度后与 `cargo build --release --locked` 生成的 `SWUCheckin.exe` / `swu-checkin.exe` 一同打包，并通过 `packaging/windows/swu-checkin-rust.iss`（沿用相同 `AppId={C5B931AB-AF09-44E4-877C-4C60C4F1B419}`）生成当前用户安装程序与完整免安装 ZIP。

产物目录必须保持 `SWUCheckin.exe`、同级 `onnxruntime.dll` 与 `ocr/` 目录（`common_old.onnx`、`charset.json`、`ocr-manifest.json`）完整；便携调试时不能只单独复制 `SWUCheckin.exe`。

## 产物、校验与来源

`dist/windows-rust/` 包含：

- `SWUCheckin-<版本>-win-x64-Setup.exe`：当前用户安装程序
- `SWUCheckin-<版本>-win-x64-Portable.zip`：完整免安装 ZIP，内附中文说明、来源及独立清单
- `SWUCheckin/`：完整原生应用目录，内含 `SWUCheckin.exe`、`swu-checkin.exe`、`onnxruntime.dll`、`ocr/`、`build-info/` 与自己的 `SHA256SUMS.txt`
- `BUILD-INFO.json`：版本、Git commit、工作区是否脏、源码树摘要、Rust 工具链、ORT/OCR 清单版本与签名声明（`"signature": "unsigned"`）
- `TOOLCHAIN.txt`：rustc / cargo、Inno Setup 版本与源码提交时间
- `LICENSE-INVENTORY.json`：项目根 LICENSE、Slint（`LicenseRef-Slint-Royalty-free-2.0`）、Cargo 依赖、`ddddocr` 与 ONNX Runtime 许可原文位置、版本、来源和 SHA256；缺项使构建失败
- `SHA256SUMS.txt`：按路径排序的文件 SHA256 清单（不包含其自身）

源文件清单由 Git 跟踪文件和未忽略的新文件组成；发行 stage 拒绝 `source_dirty=true` 且拒绝任何未经盘点的运行库/模型。摘要不是数字签名。可用 `Get-FileHash -Algorithm SHA256 <安装包路径>` 与可信渠道提供的清单核对。操作系统、编译器或压缩差异仍可能影响二进制，不声称跨机器逐字节可重现。

## CI 与离线冒烟测试

[Windows Rust Desktop 工作流](../.github/workflows/windows-desktop-rust.yml) 支持手动运行与 `release.yml` 的 `workflow_call(ref)`。PR 路径过滤与版本发布暂存由 [`release.yml`](../.github/workflows/release.yml) 统一调度。工作流运行 `scripts/windows/build-rust.ps1` 生成 Setup 与 Portable ZIP，随后在隔离目录解压 Portable ZIP 运行 `SWUCheckin.exe --self-test` 与 `swu-checkin.exe --help` 冒烟验证（本地/人工安装与原地升级验证可使用 `scripts/windows/verify-rust-upgrade.ps1`）：

- `--self-test`（合成数据验证 OCR 模型完整性、`onnxruntime.dll` 推理、上海时区、TLS 根证书、DPAPI 往返、0 字节 `LockFileEx` 锁与只读随机任务查询，不访问学校）
- 一次性 GitHub-hosted Windows runner 上的无害 `SWUCheckin-CI-*` COM 任务 XML 写入/查询/删除流程，以及受限标准权限下的 Setup 安装、Slint 主窗口响应/关闭/重开、无黑框 `--scheduled` 检查与完整卸载清理
- 从旧版 Python `v2.4.1` 目录迁移至 Rust `v3.0.0` 目录的原地覆盖/卸载兼容性（验证既有的 `desktop-credentials.dpapi`、`desktop-config.json` 与 `status.json` 完整保留）

上述 CI 使用构建机上的隔离空配置目录，不是全新 Windows 用户，也不代表所有 Windows 10/11 环境的实机支持。正式全面声明前仍建议人工在没有 Rust/Python 开发环境的干净 Windows 10/11 x64 标准用户虚拟机验证：

1. 使用新的标准用户和默认安装路径；安装不触发 UAC 提权，开始菜单双击打开 Slint GUI，无控制台黑框；关闭后重新打开，再正常关闭
2. OCR/时区/TLS 资源加载成功，中文路径与含空格路径可用
3. 默认没有已启用的定时任务；先验收只读任务，禁止以真实打卡作为构建测试
4. 关闭/重开、重复点击、离线、认证失败与取消操作不会误触发提交；界面“关于”中保留 Slint 署名弹窗
5. 从旧版 `2.4.1` 原地升级后路径与 DPAPI 配置正确保留；卸载只删除 `SWUCheckin-Desktop`、不影响旧任务或其他任务，用户设置默认保留
6. 未签名安装包可能触发 SmartScreen/安全软件提示；本项目不建议关闭系统防护或绕过安全警告，发布者应建立可信签名与分发渠道

实现参考：[Slint 文档](https://slint.dev/docs)、[Inno Setup 非管理员安装](https://jrsoftware.org/ishelp/topic_setup_privilegesrequired.htm)。正式下载入口以本仓库 [Releases](https://github.com/Maximora-byte/swu-checkin/releases) 为准。

## 体积审查

旧版 Python/PyInstaller 安装包（`v2.4.1`）在 Portable ZIP 形态下约 169 MB（Setup artifact 约 312 MB），主要来自 CPython、OpenCV、NumPy、Tcl/Tk 与 ONNX Runtime。切换至 Rust + Slint `1.16.1` 后，Portable ZIP 缩减至约 **19–21 MiB**（已包含完整 `common_old.onnx` + `onnxruntime.dll` + `charset.json` + Slint 原生渲染后端 + 全部许可原文与清单，相比 Python 基线缩减约 88%）。实际大小以对应 tag 发布页的 `ASSET-MANIFEST.json` 为准。
