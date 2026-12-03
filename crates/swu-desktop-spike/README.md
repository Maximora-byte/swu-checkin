# Slint 桌面样机

在 Windows 10/11 和 macOS 15 上用虚构文字检查中文输入、确认弹窗、结果页和辅助功能。界面输入仅用于当前进程的演示。完成确认后清空密码框，退出后丢弃其余输入。程序仅依赖 Slint，不读取项目凭据或业务状态。

## 运行

在仓库根目录运行以下命令。第一条打开桌面窗口，第二条在内存中初始化 UI、检查页面状态并渲染样机，然后退出。返回码 0 表示该次冒烟成功。

```sh
cargo run --locked -p swu-desktop-spike
cargo run --locked -p swu-desktop-spike -- --smoke-check
cargo test --locked -p swu-desktop-spike
cargo build --locked --release -p swu-desktop-spike
```

Windows 发行文件为 `target/release/swu-desktop-spike.exe`，macOS 为 `target/release/swu-desktop-spike`。用 PowerShell 的 `(Get-Item target/release/swu-desktop-spike.exe).Length` 或 macOS 的 `stat -f %z target/release/swu-desktop-spike` 记录单个文件的字节数。同时注明操作系统、架构、Rust 版本和提交。

## 下载 Windows x64 与 macOS 15 arm64 样机

在 PR 的 **Slint desktop spike** 工作流中按系统下载 `slint-spike-windows-x64-<完整提交 SHA>` 或 `slint-spike-macos-arm64-<完整提交 SHA>`。展开 GitHub 提供的 ZIP 后，从工件目录运行。

Windows PowerShell：

```powershell
$archive = 'swu-desktop-spike-windows-x64.zip'
if ((Get-FileHash $archive).Hash -ne ((Get-Content archive.sha256) -split ' ')[0]) { throw 'Archive digest mismatch' }
Expand-Archive $archive -DestinationPath spike
$exe = 'spike/swu-desktop-spike.exe'
if ((Get-FileHash $exe).Hash -ne ((Get-Content binary.sha256) -split ' ')[0]) { throw 'Executable digest mismatch' }
(Start-Process -FilePath $exe -ArgumentList '--smoke-check' -Wait -PassThru).ExitCode
Start-Process -FilePath $exe
```

macOS 终端：

```sh
shasum -a 256 -c archive.sha256
tar -xzf swu-desktop-spike-macos-arm64.tar.gz
shasum -a 256 -c binary.sha256
./swu-desktop-spike --smoke-check
./swu-desktop-spike
```

`build.txt` 记录构建源提交、架构、字节数及归档解出后的冒烟结果。同一提交的完整依赖审计输出保存在 macOS 工件的 `cargo-deny.log`。使用对应平台的最后一条命令打开原生窗口，按下表记录 IME 与读屏的实际表现。

## 实机验收

对每个操作系统及缩放设置分别登记通过、失败或待测，并保存系统版本、输入法、屏幕阅读器和失败步骤。无头冒烟不能代替这些交互检查。

| 项目 | 操作和预期结果 |
| --- | --- |
| 中文与剪贴板 | 在示例名称和确认文字框分别用微软拼音或 macOS 拼音输入多字词。检查预编辑文字、候选窗随光标移动、选词提交、中文显示和系统剪切、复制、粘贴快捷键。 |
| 密码 | 输入虚构字符串，检查默认遮罩及显示/隐藏切换；完成确认、返回输入页后字段应为空。 |
| 焦点和键盘 | 以 Tab/Shift+Tab 遍历控件并观察焦点；Enter 进入下一步。确认框首次打开应为空且未勾选；输入文字并勾选后方可确认。Esc 或“取消”返回表单，再次打开应重置确认状态。 |
| 缩放与窗口 | 在 100%、150%、200% 检查文字、图形、提示框、输入法候选窗、焦点环和窗口边缘。记录实际分辨率与有效缩放；若设备缺少某档，保留为待测。 |
| 读屏 | 打开 Windows Narrator 或 macOS VoiceOver，检查字段标签、密码遮罩、复选框状态、确认按钮可用状态、弹窗焦点及结果读出。 |
| 关于 | 从顶层“帮助 → 关于”和结果页“关于”分别打开弹窗，检查官方署名组件、文字及可访问的关闭操作。 |
| 包体 | 构建当前平台 release，记录单文件字节数。分别记录 Windows 与 macOS；如需评估安装包，另测压缩产物。 |

## 依赖和许可

样机锁定 Slint 1.16.1，选用 `LicenseRef-Slint-Royalty-free-2.0`。禁用默认特性，启用 `std`、`compat-1-2`、`backend-winit-x11`、`renderer-software` 和 `accessibility`。winit 在 Windows 和 macOS 使用原生窗口；X11 提供 Linux 编译覆盖。内置的 `AboutSlint` 组件可从顶层菜单打开。[Slint 官方许可](https://slint.dev/terms-and-conditions#royalty-free)

仓库的全目标审计还会检查 winit 在非 macOS 的 Apple 目标引用的 Skia 渲染器。许可策略将八个 `i-slint-*` 包和 `slint-macros` 的例外固定到 1.16.1。升级前须重新锁定、审计实际依赖图及许可，并复测界面。

该样机仍需上述原生环境实测。M1 门禁报告由后续 W3-B 汇总。
## 本轮实测

| 环境 | 实测结果 |
| --- | --- |
| Windows x86_64，Rust 1.89.0 | 工作区格式、锁定依赖检查、全目标 Clippy 严格检查和样机单元测试通过。release 单文件 7,187,968 字节（6.86 MiB），运行该文件的 `--smoke-check` 返回 0。 |
| Linux，cargo-deny 0.22.2 | 全目标工作区的 `licenses`、`bans`、`sources` 分别通过。完整检查因三个已有依赖告警返回 1：`chrono 0.4.45`（RUSTSEC-2026-0543）、`chrono-tz 0.10.4`（RUSTSEC-2026-0555）、已撤回的 `pin-project-lite 0.2.18`。三个版本均来自基线 `51e5976`。 |
| 原生桌面交互 | Windows IME、DPI、Narrator，以及 macOS 15 构建、包体、IME、缩放和 VoiceOver 均待实机验收。 |
