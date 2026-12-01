# SWU Checkin 三端界面改版实施计划

目标是让学生打开应用后看清今天的查寝状态、下一步可执行的操作，以及操作结果的依据。Android 沿用 Kotlin / Jetpack Compose Material 3，Windows 和 macOS 共用 Python / Tkinter ttk。三端共享视觉规则与状态语义，分别使用适合触屏、鼠标和键盘的导航。本计划以用户指定的 CampusMeow、FlClash 为设计参考。

## 1. 建立状态与布局基线

- [x] 记录现有首页、账号、查询、验证码、提交确认、错误、诊断及 Windows 计划任务的入口和回调。使用虚构账号、模拟结果截取改版前画面。
- [x] 核对 Android 的 CheckinUiState、CheckinController，以及桌面的 DesktopController、describe_result 和 CheckinResult。为初始、处理中、有待办、已确认完成、无待办、查询失败分别列出触发依据。若响应仅说明无待办，显示“当前无待办”。若无法判断是否已签到，显示本次查询结果。账号保存、诊断成功及日志输出不能覆盖签到状态。
- [ ] 在手机与桌面各出一张首页布局稿，以“日期 → 状态与依据 → 主操作 → 最近结果”为阅读顺序。首次使用引导填写账号，已有账号时优先显示查询，查到待办后沿用原有提交确认流程。

## 2. 建立三端视觉规范

- [x] 参考 CampusMeow 的高亮蓝 #0082F9。大面积仅用低饱和浅蓝，实心主按钮用更深的蓝配白字。独立定义浅色和深色下的背景、卡片、正文、次要文字、焦点与成功／提醒／错误颜色。正文对比度目标至少 4.5:1，状态同时有图标和文字。
- [x] 页面留白按 8 的倍数组织，移动页边距建议 16 dp，桌面 24 个逻辑像素。首页状态卡为最大层级，设置项采用带标题的紧凑列表。仅主操作使用实心蓝。Android 使用连续圆角观感，桌面使用 ttk 控件保留键盘焦点与系统字体。
- [x] Android 在 SwuTheme.kt 落实主题并移除 SwuUi.kt 内固定绿色渐变。桌面在 src/swu_checkin/desktop.py 的样式入口按语义配置 ttk，并同步输入框、日志和选中态。桌面启动时读取系统外观，无法读取时采用浅色。

## 3. Android 页面实施

- [x] 在 SwuUi.kt 将现有长页面组织为“概览、账号、更多”。窄屏底部导航，建议可用宽度达到 600 dp 时切换侧栏。账号、查询中状态和待确认操作由现有控制器统一持有。
- [x] 概览展示状态卡、上下文主操作和最近结果。账号页承接填写、显示密码、记住、载入和清除。更多页承接诊断、环境与使用说明。验证码和手动确认沿用现有交互入口。
- [x] 更新 DesignPreviewActivity.kt 的示例状态及 CheckinUiTest.kt、DiagnosticsUiTest.kt 的导航路径。用模拟数据验证查询、重复点击、切页、取消及返回。系统字体放大到 200% 时允许换行，确认按钮可滚动到达；触控目标至少 48 dp。

## 4. Windows 与 macOS 页面实施

- [x] 在 DesktopApp 中构建共用导航和内容区。宽窗口使用左侧导航，窄窗口切换为顶部导航；概览从“状态和操作＋最近结果”双栏收为单栏。缩放或切页时复用变量与日志，保留输入和后台任务进度。
- [x] Windows 账号页沿用 DPAPI 操作。设置页呈现当前计划状态、时间和更改入口；启用计划仍需现有单独确认。验证 100%、150%、200% 显示缩放及 Tab、Enter、Esc 操作。
- [x] macOS 复用页面结构，由 DesktopPresentation 控制功能入口。账号保存与删除沿用钥匙串，保留显式保存、原生退出处理和现有调度能力边界。用实际 macOS 会话检查浅深主题、输入焦点、对话框和 Command-Q。
- [x] 桌面回归覆盖账号已保存但尚未验证、查询失败后重试、任务运行中切页、取消提交和关闭窗口。使用测试后端断言启动、导航及取消确认产生零次提交。

## 5. 构建与交付验收

- [x] 运行 python -m pytest tests/test_desktop.py tests/test_desktop_backend.py tests/test_macos_backend.py，并运行与实际改动相关的打包测试。
- [x] 在 android 目录运行 .\gradlew.bat :app:assembleDebug 和 .\gradlew.bat :app:connectedDebugAndroidTest。复核现有预览生成与像素校验脚本的区域断言，使其覆盖新版状态卡和布局。
- [ ] 输出 Android 手机浅色、深色、大字号、宽屏四组截图，以及 Windows 和 macOS 的浅色、深色、窄窗口截图。逐项检查文字截断、焦点顺序、读屏标签、主题对比度及验证码弹出后的操作可达性。
- [x] 交付时列明构建、测试和实际运行的平台。缺少原生宿主的项目标记待验；视觉验收使用模拟数据，无须真实提交签到。

执行顺序为 1 → 2 → 3、4 → 5。Android 与桌面共用第一、二步的结论，Windows 与 macOS 共用第四步的实现，分别做平台验收。

## 实施与验证记录

功能提交为 `5ea5c00`。Windows 和 macOS 共用 ttk 前端，Android 使用 Compose。布局评审使用原生窗口和 debug 合成预览，直接在可运行界面上修订了窄屏控件裁切、键盘焦点、滚动起点和凭据变更后的状态。测试全程使用合成输入。

| 平台 | 已验证的结果 |
| --- | --- |
| Android | API 24 / 4 KB、API 35 / 4 KB、API 35 / 16 KB 各验证首次安装、覆盖安装和清除数据。每种组合运行 10 项设备测试，共通过 90 次。手机浅色、深色、200% 字号和横屏侧栏均有实际截图。见 [原生运行](https://github.com/Maximora-byte/swu-checkin/actions/runs/46615871181) 和 [界面预览](../../../android/artwork/README.md)。 |
| Windows | 原生 Tk 窗口检查浅深色、窄窗口、键盘焦点，Tk 以 100%、150%、200% 缩放验证布局。230 项桌面相关测试通过。免安装 ZIP 在隔离配置下解压、自检、启动和退出。见 [Windows 指南](../../windows-desktop.md)。 |
| macOS | macOS 15 Apple Silicon 与 Intel 原生运行均完成截图、全量单测、钥匙串测试、应用打包和离线自检，并验证 Aqua 退出回调。见 [双架构 CI](https://github.com/Maximora-byte/swu-checkin/actions/runs/46614040505) 和 [macOS 指南](../../macos-desktop.md)。 |
| Linux 回归 | 独立 Linux 文件系统运行 pytest，1,401 项通过、7 项跳过；Ruff 检查、格式检查和 Linux 目标 mypy 均通过。 |

验证范围为 Windows 实际桌面、macOS 托管原生桌面和 Android 模拟器。窗口实测覆盖键盘焦点，移动端验证 UI 语义节点与触控目标；真机触感及 VoiceOver、TalkBack 的实际朗读体验待实机检查。开发预览包未发布为正式版本。
