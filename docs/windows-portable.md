# Windows 免安装版（`v3.0.0` Rust 原生版）

免安装版是 Rust + Slint 原生桌面应用的独立 **Portable ZIP**：全部解压后，双击 `SWUCheckin/SWUCheckin.exe` 即可打开中文窗口，内置 `onnxruntime.dll`、经过 SHA-256 核验的 OCR 模型与 `swu-checkin.exe`，不需要安装程序、Python、uv 或管理员权限（包体 `≤ 35 MiB`）。它与安装版使用相同的二进制与业务核心，未增加新的签到入口。不要只复制 EXE，也不要从压缩包预览中运行。

支持目标为 Windows 10/11 x64；当前自动化验证环境为 Windows Server / GitHub `windows-latest` Runner。干净 Windows 10/11 标准用户实机、SmartScreen 和组织设备策略验收仍未完成。产物未签名；请勿关闭安全防护或绕过安全警告。

## 下载、校验与启动

1. 从本仓库 [Releases](https://github.com/Maximora-byte/swu-checkin/releases/latest) 选择实际列出的资产，并核对来源。当前最新正式版为 **[v3.0.0](https://github.com/Maximora-byte/swu-checkin/releases/tag/v3.0.0)**，选择 `SWUCheckin-3.0.0-win-x64-Portable.zip`
2. 文件名为 `SWUCheckin-<版本>-win-x64-Portable.zip`。Actions 预检下载可能多包一层 artifact ZIP：先解压外层，再完整解压这个 `Portable.zip`
3. 用 PowerShell `Get-FileHash -Algorithm SHA256 '下载目录\SWUCheckin-<版本>-win-x64-Portable.zip'` 对照 Release 页 `SHA256SUMS.txt`；仓库内也可运行 `.\scripts\windows\verify-rust-upgrade.ps1 -PortableZip <路径> -ExpectedVersion 3.0.0` 在隔离沙箱自动化校验
4. 右键 ZIP 选择“全部解压缩”，放到当前用户可访问的本地目录，例如 `文档\SWU Checkin\`。目录可以有空格和中文
5. 双击解压目录中的 `SWUCheckin.exe`。默认仅恢复本地状态，不联网、登录、提交签到或新建计划任务。先阅读包内 `README-PORTABLE.txt`

当前发行文件为 `SWUCheckin-3.0.0-win-x64-Portable.zip`，下载见 [v3.0.0](https://github.com/Maximora-byte/swu-checkin/releases/tag/v3.0.0)。完整 ZIP 内附来源信息、项目与第三方（含 Rust crate、Slint `Royalty-free 2.0`、ONNX Runtime `1.23.2` 与 `ddddocr 1.6.1`）许可与逐文件校验。旧版 `v2.4.1` 文件和许可要求按原发行说明保留。

GitHub 自动生成的 `Source code (zip)` 是源码，不是免安装程序。安装程序 `*-Setup.exe`、Python wheel/sdist、Actions 外层 ZIP 与内部 `*-Portable.zip` 是不同文件。

## 什么会随文件夹移动

应用及其运行资源随整个 `SWUCheckin/` 文件夹移动。账号数据**不**随它移动：

- 配置、状态、凭据与 token cache 仍在 `%LOCALAPPDATA%\SWUCheckin`；没有新增应用目录内的明文凭据文件、`portable.ini` 或自动迁移逻辑
- 显式保存的账号和密码仍由 Windows **当前用户 DPAPI** 保护；不能承诺跨电脑、跨 Windows 用户解密。复制程序到其他用户或电脑后，应重新输入并按需保存账号
- 同一用户的安装版与免安装版共用数据目录、桌面任务名与正式签到运行锁。建议同一时间只用一份应用；不要把两份应用当作独立账号配置
- 删除 ZIP 或应用目录不会删除数据或停用已有任务。清理数据前，先关闭任务和全部应用，并确认没有仍在使用该目录的旧脚本部署

DPAPI、显式保存、只读探测、正式签到确认和错误处理均沿用[桌面版说明](windows-desktop.md)。此处“免安装”不等于凭据可便携。

## 移动、升级、删除与计划任务

只手动使用且没有启用计划任务时，关闭应用后即可移动完整目录再打开。从旧版 Python `v2.4.1` 升级请完整解压新包到新目录或替换整个应用目录（**不要保留旧 Python 的 `_internal` 目录，也不要在运行时覆盖**）。

如果曾明确启用 `SWUCheckin-Desktop`：任务保存启用时的 EXE **绝对路径**，不会随目录移动，也不会自动升级。

1. 移动、重命名、升级、删除目录，或在安装版/免安装版之间切换前，先从旧应用关闭每日任务，并在任务计划程序确认已删除
2. 如界面提示任务状态未知、删除失败或无法确认，停止后续移动/删除，先核实任务状态。不要把未知当作已关闭，也不要盲目再注册一份
3. 关闭所有窗口，解压新包到新的固定本地目录，确认可以打开后再删除旧目录
4. 只有需要时再明确启用任务，并核对任务动作的 EXE 路径已指向新目录

应用不会替你迁移、重新注册或自动启用任务。旧路径不存在时任务会失败；旧副本仍在时可能继续运行。关闭窗口不等于停止已授权的后台任务。移动U盘、临时解压目录或会自动清理的下载目录不适合有定时任务的使用方式。

## 构建与 CI 验证

运行 `scripts/windows/build-rust.ps1`，生成 `SWUCheckin-<版本>-win-x64-Portable.zip` 与安装器。内部只有一个 `SWUCheckin/` 根目录，包含：

- `SWUCheckin.exe`（Slint 原生界面 + `--scheduled` 无黑框入口）、`swu-checkin.exe`、`onnxruntime.dll` 与 `ocr/`（`common_old.onnx`、`charset.json`、`ocr-manifest.json`）
- `README-PORTABLE.txt`：无需联网阅读的中文启动、存储、迁移与安全说明
- `BUILD-INFO.json`：版本、源码 commit/dirty、`ocr_bundled=true`、Rustc 与 ORT 元数据
- `LICENSE-INVENTORY.json`、`LICENSE` 及 `build-info/licenses/`：项目许可、Slint、全部 Rust runtime crate、ONNX Runtime `1.23.2` 与 `ddddocr 1.6.1` MIT 许可原文与 SHA256；构建缺项会失败
- `SHA256SUMS.txt`：逐文件校验（不含清单自身）；外层分发清单另含 ZIP 本身的哈希

[Windows Rust 工作流](../.github/workflows/windows-desktop-rust.yml) 与仓库内的 [`scripts/windows/verify-rust-upgrade.ps1`](../scripts/windows/verify-rust-upgrade.ps1) 在**隔离临时环境**验收 Portable ZIP 与 Setup 包：隔离用户数据目录、移除开发环境、解压到含中文路径的目录、核对 `CompanyName=MatchAll`、逐文件校验 `SHA256SUMS.txt` 与 OCR 清单、运行 `--self-test` 真实加载 ORT 完成合成 OCR 自检并验证 CLI `--help`/`--version`/`status`，确保未向隔离用户目录写入任何残留文件。

隔离沙箱检查不等同干净 Windows 10/11 实机验收；版本说明见 [v3.0.0](releases/v3.0.0.md)。

## 待人工验收

请仅在自己审阅来源并且安全策略允许的设备上测试，不关闭系统防护：

- 干净 Windows 10、Windows 11 x64 标准用户，没有 Python/uv；用系统解压后直接运行
- 带下载来源标记的 ZIP、SmartScreen/杀毒策略的实际表现，中文路径和正常关闭重开
- 不启用任务时移动整个目录，再打开；确认旧数据仍只在当前用户数据目录
- 显式保存测试数据后的 DPAPI 仅当前用户可读取，以及跨用户/电脑不会被误当成可迁移凭据
- 如要测试计划任务移动/升级，先停用确认删除；不得以真实学校账号执行未授权签到

本工具沿用学校记录的寝室坐标，不测量真实 GPS、不证明本人在寝。仅在本人确实在寝且符合学校规则时执行正式签到。
