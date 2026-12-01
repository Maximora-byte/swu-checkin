# Android 运行环境与历史验收

本文记录 Android 移植的运行环境验证和历史验收。当前源码为 [1.1.4 手动客户端](android-client.md)，增加原创图标、浅深色卡片界面和可读的检测结果；沿用独立包名、持久签名非调试构建与完整许可核验。业务 UI 支持登录、人工验证码、加密账号、只读查询和确认后的手动签到。启动不会联网；环境检测页不接触账号或学校服务，公共 HTTPS 检查仅访问 `https://www.python.org/robots.txt`。

0.1.0 功能版已通过 [PR #38](https://github.com/Maximora-byte/swu-checkin/pull/38) 合并；旧 debug 包本机/云端各 63 项及哈希见 [历史记录](android-client.md#2026-10-02-功能版验收记录)。此前 0.1.1-preview 在 API24/4 KB、API35/4 KB、API35/16 KB 模拟器各通过 20 项生产 APK 验收，共 60 项；精确包哈希、失败与重跑见 [候选验证状态](android-client.md#011-preview-候选验证状态)。0.1.2 新界面另见 [版本说明](releases/android-0.1.2-ui.md)，不沿用旧包测试数。当前正式发行说明见 [v2.4.1](releases/v2.4.1.md)，最终 APK 验收以该发布页的独立报告为准。下文四项/12 项明确属于旧环境 APK，不代表当前功能版 debug 十项或 release 九项测试。

0.1.2 持久签名生产 APK 在三组官方模拟器共 60 项通过，另于 2026-10-03 在 vivo V2405A / Android 16 / API36 / arm64-v8a / 4 KB 真机共 20 项一次通过；真机还检查浅深色、大字号、密码显隐与输入法。两组验收分开记录，不使用真实学校账号；具体包身份与证据见 [0.1.2 真机验收](releases/android-0.1.2-physical-acceptance.json)。

## 选型与官方依据

2026-10-02 核对官方资料：

- [Chaquopy 版本矩阵](https://chaquo.com/chaquopy/doc/current/versions.html)：固定 17.0.0，支持 Python 3.13，最低 API 24（Android 7.0）
- [Chaquopy Gradle 配置](https://chaquo.com/chaquopy/doc/current/android.html)：Python 3.12+ 只有 64 位；本 APK 固定 `arm64-v8a` 与 `x86_64`，宿主构建同样使用 Python 3.13
- [AGP 8.13 官方兼容说明](https://developer.android.com/build/releases/agp-8-13-0-release-notes)：固定 AGP 8.13.2 / Gradle 8.13 / JDK 17，compile/target SDK 36
- [Compose 编译器配置](https://developer.android.com/develop/ui/compose/setup-compose-dependencies-and-compiler)：Kotlin 与 Compose compiler plugin 同版本；这里采用可独立更新的固定兼容组合 Kotlin 2.2.21 / Compose BOM 2025.12.01，而非动态 latest

版本矩阵只是构建候选依据，不证明某台手机可运行。`minSdk=24` 不代表支持 Android 7 的 32 位手机；32 位 ABI 不在支持范围。

## 边界

- Kotlin + Jetpack Compose 提供手动客户端与独立环境检测页；Chaquopy 加载仓库原有 Python 核心，不复制签到逻辑
- Android 单独固定纯 Python 运行依赖于 [`requirements-android.txt`](../android/requirements-android.txt)，包括明确打包的 tzdata；默认桌面/CLI 依赖与 uv.lock 不变
- 不打包 ddddocr、Pillow、ONNX、OpenCV，不假设桌面原生 wheel 能在 Android 工作；核心依赖验证码提供器的惰性 OCR 接缝
- 只声明 INTERNET，无位置、后台定位、闹钟、启动广播、外部存储或通知权限；无 WorkManager/自动签到
- 禁用应用备份，测试文件位于应用 `noBackupFilesDir` 下，不写 Python 源码/解压目录
- 环境测试使用无网络锁争用函数；客户端使用同一 `RuntimeLock` 实现，合成业务测试不向学校发出请求
- 学校返回的宿舍坐标不是真实 GPS，也不能证明本人在寝；后续手动签到仍必须由用户确认本人在寝并遵守学校规定

## 构建与 CI

已安装官方 Android SDK 且已自行接受 SDK 条款的开发环境：

```bash
uv python install 3.13
export PATH="$(dirname "$(uv python find 3.13)"):$PATH"
cd android
./gradlew :app:assembleDebug :app:assembleDebugAndroidTest :app:lintDebug
./gradlew :app:connectedDebugAndroidTest
```

Gradle wrapper 与 distribution 都校验固定 SHA256。SDK 路径放本地 `android/local.properties` 或 `ANDROID_HOME`，不得提交。工作流使用 GitHub runner 已安装的官方工具和已有 SDK 许可，不自动接受新条款。较新的 x86_64 Android 在纯软件模拟下可能发生系统 watchdog/进程崩溃；CI 要求硬件加速，限定 GitHub-hosted 一次性 VM，只给当前测试用户 `/dev/kvm` 的 0600 访问权限。拒绝在自托管机器上修改设备权限，不开放世界可写权限，不修改用户电脑的虚拟化设置。

CI API24 保留 1536 MB / 2 核的轻量配置；API35 普通镜像固定 4096 MB 内存，API36 的 16 KB 镜像固定 6144 MB，均为 4 核并记录配置。16 KB 官方 Google 镜像在默认 2560 MB 下曾触发 `lowmemorykiller`，前台测试进程被系统杀死；该失败必须保留系统日志并通过增加模拟器内存重新验证，不能忽略失败或降低测试要求。本机启动上述两种镜像也应显式传入 `-memory 4096` / `-memory 6144` 和 `-accel on`。

[`android-feasibility.yml`](../.github/workflows/android-feasibility.yml) 分别构建双 ABI debug APK、运行 lint、核对 Python/ABI 与实际许可，并在 API24/4 KB、API35/4 KB、API36/16 KB x86_64 模拟器执行 instrumentation。它支持手动运行和 Release 预检的精确 `workflow_call(ref)`；PR 由 `release.yml` 的路径规则统一触发，原生工作流不再独立重复响应 PR。手动运行默认使用 `github.sha`。API35 实际页大小必须匹配矩阵。debug 每状态十项 × 首装/覆盖/清数据共 30 项，第二进程锁探针仅在 debug。公共 HTTPS 需网络，失败不改写为通过；各行使用 package job 的同一 APK/test APK，核对源 commit 和 SHA256。debug 临时证书包不会自动公开为 Release。

持久签名 release 单独检查 canonical ID、版本、非 debuggable、内嵌 `assets/BUILD-INFO.json` 的干净 commit/tree、许可证清单、证书和全部 ELF/ZIP 16 KB 对齐；来源必须与当前选定源码一致，脏工作区拒绝发行构建。一次性模拟器脚本仅接受未装正式包名的环境，每行九项共享生产测试 × 三安装状态，再加合成账号同证书重装保持两项共 29。详细构建、签名保管与验收状态见 [客户端指南](android-client.md)。

### 2026-12-01 16 KiB 模拟器崩溃排查

在 GitHub-hosted KVM runner 上，固定 Emulator 37.3.10.0、x86_64、6144 MB 和同一对已校验的 debug APK。每轮冷启动都先确认应用与测试包尚未安装，打开系统设置并观察 90 秒，然后验证首次安装、覆盖安装、清除数据三种场景，每种执行 10 项 instrumentation。

| 配置 | 冷启动观察 |
| --- | --- |
| API 35 Google APIs，build 12960925，4 核 | 3/3 有系统组件原生崩溃。其中 2/3 在安装 APK 前已经发生，涉及 Google Play 服务和 Google 搜索。2/3 的全部应用测试仍然通过。 |
| 同一 API 35 镜像，1 核 | 首批 3/3 完成测试且崩溃日志为空。另做 5 次无预热冷启动，2 次出现系统组件致命错误，另有一次界面测试未找到查询按钮。降到单核不能稳定消除故障。 |
| API 35 Google Play，4 核 | 3 次均在安装应用前启动超时，没有取得可用于验收的结果。 |
| API 36 Google APIs，build 13894323，4 核 | 首批 3/3 完成三种安装场景，安装前及测试结束时崩溃日志均为空。 |

实验记录可在[核心数对照](https://github.com/Maximora-byte/swu-checkin/actions/runs/46646134994)、[单核加跑](https://github.com/Maximora-byte/swu-checkin/actions/runs/46647427033)和[系统镜像对照](https://github.com/Maximora-byte/swu-checkin/actions/runs/46648464774)中复查。比较所用应用 APK 的 SHA-256 为 `fc47ec89499c504b6d5dc9af98dae1ca2c8180023be811cb2a5a4428094b1b8b`。

16 KiB 门禁读取实际 API、页大小、在线核心数和镜像指纹，并检查测试前后 `system_server` PID 与整个 guest 的崩溃日志。旧镜像中应用进程自身也出现过一次 Compose/ART 栈的 SIGSEGV；没有证据能把这一次单独定位到模拟器、ART 或业务代码。此次调查针对 x86_64 模拟器，真实 ARM64 设备仍需独立验收。

最终测试使用 API 36 的 `google_apis_ps16k;x86_64`，SDK 镜像 revision 7。独立复核 5 台新 runner（包含 Intel 和 AMD），加上常规矩阵中的 1 台，共 6 次冷启动、180 次测试执行。6 次使用同一对 APK，未经预热及作业重试，报告均为 4 个在线核心、16384 字节页、相同的起止 `system_server` PID，验收与清理时保存的崩溃日志均为空。应用 APK SHA-256 为 `396ad9e010f3a01d5f7ad0619d5c74a133542917f01805e4e6092587ba550690`。测试另外校验输入后的页签、凭据和按钮状态，以区分导航断言失败与进程崩溃；生产应用源码未改动。[5 次独立冷启动](https://github.com/Maximora-byte/swu-checkin/actions/runs/46650327924) · [常规矩阵的 16 KiB 作业](https://github.com/Maximora-byte/swu-checkin/actions/runs/46649678736/job/142652098296)

### Windows 本机构建与明确设备验收

官方 JDK 17、Android SDK 可以独立放在项目的 `.local-tools/` 下（已忽略，不提交下载文件）。将 JDK 放在 `.local-tools/jdk17*/jdk-*`，SDK 放在 `.local-tools/android-sdk`；Python 3.13 需可执行。当前终端加载：

```powershell
. ./scripts/android/env.ps1
# 如需要使用已有下载代理，可传 -DownloadProxy http://127.0.0.1:7897
./android/gradlew.bat -p android --no-daemon :app:assembleDebug :app:assembleDebugAndroidTest :app:lintDebug
emulator -accel-check
adb devices
```

创建并启动 Google 官方 API35 普通/`google_apis_ps16k` 镜像后，使用明确的 adb serial 测试。`verify_device.py` 不选取列表中的第一台设备；API、ABI、真实页大小必须匹配，证据目录必须是新目录，避免旧的成功报告掩盖本次失败：

```powershell
python scripts/android/verify_device.py --adb "$env:ANDROID_HOME/platform-tools/adb.exe" `
  --serial emulator-5556 --api 35 --abi x86_64 --page-size 16384 `
  --apk android/app/build/outputs/apk/debug/app-debug.apk `
  --test-apk android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk `
  --evidence-dir .local-tools/evidence/api35-16k-run1 --system-logs
```

系统日志开关仅允许一次性模拟器。脚本只卸载/清除无已保存账号的测试安装，不清除整个设备；同版本覆盖安装不代表跨版本升级迁移。普通镜像应使用 `--page-size 4096`，真实 arm64 手机应使用 `--abi arm64-v8a` 并填入实测页大小。

真实手机需要解锁、保持亮屏并让验证应用留在前台；系统出现 USB 安装提示时，允许验证 APK 与测试包安装。脚本每轮会先打开验证应用，避免从后台启动页面被设备限制。Android 7 缺少 `getconf` 时读取 `/proc/self/smaps` 的真实 `KernelPageSize`；读取失败仍算失败，不假定为 4 KB。界面测试包含启动和清理阶段在内的 300 秒超时，超时仍算失败。当前客户端验收每轮十项；脚本发现已有加密账号或无法确认测试安装为空时，拒绝卸载/清数据。

### 2026-10-02 原可行性 APK 真机验收（历史）

vivo X200 Pro，Android 16 / API36，`arm64-v8a`，实际内存页大小 `4096`。修复前发现标题与状态栏重叠；按 [Compose 官方系统边距说明](https://developer.android.com/develop/ui/compose/system/insets-ui)使用安全显示区域边距，并允许页面滚动后，真机界面已确认避开系统栏。首次测试遇到前台中断和持续等待，主动停止并保留失败记录；修复版保持在前台重新验收，三种安装状态各四项、共 12 项全部通过。

覆盖 embedded Python 核心、私有存储、时区、跨进程锁及持有进程退出后的释放、校验证书的公共 HTTPS、实际按钮点击与 Activity 重建。已核对本机修复版 APK SHA256 `d8926afa3e20cbc3500d4a902caa7e0eb42c40309853d4ba474d18c6f0268d4f`；不记录手机序列号和个人信息。

同一修复版 APK 在本机官方 API24 / 4 KB 与 API35 / 16 KB x86_64 模拟器上各通过三轮、12 项测试；验收脚本相关主机回归 31 passed。云端当前结果与原始失败证据记录在 PR，不用本机结果改写云端结果。

以上 SHA256 和 12 项结果属于原可行性 APK，不能用于证明后来新增的账号界面通过。当前手动客户端须核对自己的源码、包哈希和对应变体测试结果。该历史环境验收当时没有覆盖 16 KB 真机、跨版本数据迁移和真实学校账号网络登录；后续限定范围的升级检查与只读登录反馈见 [客户端指南](android-client.md)，不能回写为旧 APK 的测试结果。

## 历史运行环境门槛与后续验证边界

下列勾选记录属于原环境/早期客户端验证，保留其原始范围。当前 1.1.4 的发行、升级和验收以 [v2.4.1](releases/v2.4.1.md) 及最终包报告为准；不能把历史列表视为新包测试结果。

必须区分本机 Python 单元测试、APK 构建、Android 模拟器、真实设备四类证据。PR 中记录实际 commit、run 与结果；没有执行的项目保持“未验证”。

- [x] 双 ABI APK 构建与 lint 通过，APK 中确有 Python 3.13 且无桌面 OCR 依赖
- [x] API24/4 KB、API35/4 KB 和 API35/16 KB 模拟器：核心 import、tzdata、app-private 读写、统一运行锁、验证证书的 HTTPS、按钮点击及页面重建（具体本机/云端证据与各次失败见 PR）
- [x] arm64 / 4 KB 真机：以上全部检查；记录 Android 版本、ABI、页大小，不记录序列号/个人信息
- [ ] 真机 16 KB 页大小兼容性（若支持范围内），模拟器不能替代对应真机结果
- [x] Android 跨进程锁与进程被杀后的释放（debug-only 私有第二进程测试，arm64 / 4 KB 真机与模拟器均通过）
- [x] 同版本覆盖安装与清除数据后的重新启动（真机与模拟器均通过）；跨版本升级迁移仍待后续验证

Windows 可通过项目内工具链构建和验收。后续客户端范围推进到人工验证码、AndroidKeystore、中文只读诊断、任务待签/已签与确认后的单次手动签到，并独立验证新增界面；16 KB 真机没有可用设备，继续明确保留未验证，不宣称全部设备兼容；当前正式分发范围见 v2.1.1 说明。任何真实学校账号测试须另行授权；不把真实签到用作验收。

旧 0.1.0 debug 验收包缺少项目/Chaquopy 版权材料，这项历史阻塞保留；本轮已补入实际项目、Chaquopy、CPython/运行库、Python/Maven 依赖及 vendor 原文与哈希清单，并让 APK 检查拒绝缺失/篡改/未审核依赖集。最终新包必须独立核对其内容、来源、签名和验收，不能用历史环境测试代替发行检查。
