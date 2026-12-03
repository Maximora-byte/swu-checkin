# M1 门禁实测报告

**结论：NO-GO。** 截至 2026-12-03（北京时间），CLI 发布包、桌面实机交互和 Android UniFFI 三条验收线尚未全部通过。Phase 4–6 的全量客户端迁移继续等待。基线为 `main@8263c174`；分支样机及未合并 PR 单独标明。[计划与验收条件](../plans/2026-12-02-rust-workspace-refactor.md)

| 验收线 | 已核实 | 仍需验收 |
| --- | --- | --- |
| Linux / Windows CLI | Windows / Linux x64 无 OCR 单文件压缩包均低于 6 MiB；Windows、Linux 离线差分分别为 8/8；官方 ORT 包五个目标库可读 | 两平台含 OCR 构建、首次推理与真正冷启动；Linux 发行兼容性 |
| Windows / macOS Slint | Windows x64 样机单文件及无头冒烟，Linux / Windows CI | Windows、macOS 原生输入与读屏，macOS 产物和包体，完整依赖审计 |
| Android UniFFI | 已核对 Rust crate、Gradle 配置及本地 APK 内容 | 双 ABI 原型 APK 与 ELF、Kotlin ↔ Rust 回调、分 ABI 体积及 16 KiB 对齐 |

## CLI 体积、性能与差分

验收预算为无 OCR 压缩发行包每架构 ≤ 6 MiB，含 OCR 压缩发行包每架构 ≤ 25 MiB。CLI 草稿 #97（`a3fd258`）基于通知草稿 #96（`e6920ef`）。体积和运行测量使用 release、关闭默认特性与测试钩子；离线差分单独启用契约测试特性。

| 平台 / 构建 | 可执行文件（字节） | 单文件压缩包（字节） | 首次 / 中位耗时 | 内存峰值 | 体积预算 |
| --- | ---: | ---: | --- | ---: | --- |
| Windows x64，无 OCR | 4,389,376 | 1,572,930，ZIP Deflate 9 | 115.9644 / 6.5895 ms | 6,361,088 B，峰值工作集 | 本次封包通过 ≤ 6 MiB |
| Linux x64，无 OCR | 5,247,000 | 1,731,151，ustar + gzip -9n | 4.710379 / 1.135384 ms | 4,996 KiB，最大 RSS | 本次封包通过 ≤ 6 MiB |
| Windows / Linux，含 OCR | 待测 | 待测 | 首次启动及首次 OCR 待测 | 待测 | 待核 ≤ 25 MiB / 架构 |

在独立临时目录中移除 SWU 相关环境变量，运行 `status --file missing.json` 七次，Windows 均退出 0。首个样本未清系统缓存，表中中位数覆盖七次；峰值工作集为 Win32 `GetProcessMemoryInfo` 记录的七次最大值。Windows 可执行文件 SHA-256 为 `e620550e2a9d7375b4671e9448a27e655151c5a3adf12adfe8af2cd1569589a7`。

Linux 测量在 WSL2 Ubuntu 24.04 x64 上进行，rustc 1.100.1，构建参数为 `--release --locked --offline --no-default-features`。使用固定 uid/gid 和 mtime 的单文件 ustar 及 `gzip -9n`。ELF 的 SHA-256 为 `5bfcddd708b70da0abdcf6b8b0067093126e4a6817d0656f2a333ca67a6f60d7`，压缩包 SHA-256 为 `f83d68aeffde0658cee5bd08cbad8be4d57f858f70205f59ce95fd95ed7f86af`。用原生 C 的 `posix_spawn` 启动七个独立的缺文件 `status` 进程，`CLOCK_MONOTONIC_RAW` 计时，`wait4` 采集资源占用；耗时依次为 4.710379、1.102037、1.088228、1.852244、1.020077、3.049885、1.135384 ms，峰值 RSS 中位数为 4,788 KiB。编译、散列、压缩与预验证已温热页缓存；真正冷启动、Linux 低 glibc 发行基线及其他架构仍待实测。

Windows 和 Linux 分别用启用 `contract-offline` 的 Rust 二进制与 Python CLI 在回环桩上对照，两个平台均为 **8/8 通过**。两平台的无该特性构建均拒绝隐藏握手；生产二进制测试另检查 `SWU_CONTRACT_URL` 及 `contract-offline-version` 字符串不存在。用例执行服务编排代码，由本地桩替代认证与学校网络 I/O；结果限于离线契约。独立通知引擎已提交草稿 #96，覆盖通知发送隔离与防重标记。候选程序仍缺少 `setup`、`doctor`、线上 `probe` 和正式 `run` 的生产接线。[CLI PR](https://github.com/Maximora-byte/swu-checkin/pull/97) · [通知 PR](https://github.com/Maximora-byte/swu-checkin/pull/96)

Task 11 的低 glibc 构建、systemd 兼容验证和正式发布流水线尚待交付。表中 ZIP 和 tar.gz 均为本机为测量体积生成的单文件归档，正式分发包及其目标环境安装测试仍待产出。

### ONNX Runtime 供应链

本次从官方 NuGet 端点实际取得 `Microsoft.ML.OnnxRuntime 1.23.2`，HTTP 200，包长 **123,371,574 字节**，SHA-256 为 `25fe172f7fcdf34f2b5b02c8b997f6b88abc282956849d4af4335af23d0c4e4a`。已读取 ZIP 中以下五个目标文件；包内也存在 `.signature.p7s`。本次核查范围为下载、哈希与目录读取，签名信任链、目标系统加载和首次推理仍待验证。[官方包页面](https://www.nuget.org/packages/Microsoft.ML.OnnxRuntime/1.23.2) · [官方包下载](https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.23.2/microsoft.ml.onnxruntime.1.23.2.nupkg)

| 目标 | 包内文件 | 解压字节数 |
| --- | --- | ---: |
| Windows x64 | `runtimes/win-x64/native/onnxruntime.dll` | 14,186,016 |
| Linux x64 | `runtimes/linux-x64/native/libonnxruntime.so` | 22,326,072 |
| Linux arm64 | `runtimes/linux-arm64/native/libonnxruntime.so` | 18,693,384 |
| macOS arm64 | `runtimes/osx-arm64/native/libonnxruntime.dylib` | 35,138,784 |
| macOS x64 | `runtimes/osx-x64/native/libonnxruntime.dylib` | 39,742,608 |

上述大小仅计单个原生库。含 OCR 的应用打包预算仍须按各平台实际分发档案测量。

## 桌面 Slint 样机

核查对象为草稿 PR #93，提交 `852adbb1`。在其干净工作树上核对 Windows x64 release 单文件，大小 **7,187,968 字节（6.86 MiB）**，SHA-256 为 `ec6558500596f8a7d4611ceb897562c5a47016037c7e309bcbd0d7453b0ced2b`。重新运行该文件的 `--smoke-check` 返回 0。样机用内存软件窗口检验渲染、确认状态、页面流转和关于窗口。35 MiB 的桌面图形发行包预算仍待正式封包后评估。[样机源码与验证清单](https://github.com/Maximora-byte/swu-checkin/tree/852adbb17071c7807ea9e9e7cc1aff9b52120a25/crates/swu-desktop-spike)

#93 的 Linux / Windows Rust 检查和汇总质量检查通过；该次 CI 未运行 macOS 或 Android 作业，GitHub Actions 工件列表为空。Slint 采用 Royalty-free 2.0，`licenses`、`bans`、`sources` 分项通过。#93 记录的完整 `cargo deny check` 因两个停维护通告（`chrono`、`chrono-tz`）和已撤回的 `pin-project-lite 0.2.18` 返回 1。#95 在独立分支更新至 `0.2.19` 并通过 Linux / Windows CI，核查时仍未合并，也未提供 #93 更新依赖后的完整审计或 macOS 原生实测。[#93 CI](https://github.com/Maximora-byte/swu-checkin/actions/runs/47003416741) · [#93 合并阻挡](https://github.com/Maximora-byte/swu-checkin/pull/93) · [#95 与检查](https://github.com/Maximora-byte/swu-checkin/pull/95)

| 平台 | 仍需原生实测并记录 |
| --- | --- |
| Windows 10 / 11 | 微软拼音预编辑和候选窗跟随、中文字体与剪贴板、Tab/Enter/Esc 焦点、100%/150%/200% 缩放、Narrator |
| macOS 15 | release 架构与文件大小、原生启动、拼音预编辑和候选窗跟随、字体与剪贴板、键盘焦点、三档缩放和 VoiceOver |

## Android UniFFI

基线 `swu-android-ffi` 声明了 `cdylib` 和 `rlib`，源码仍只有模块说明。该 crate 没有 UniFFI 依赖或回调接口。Gradle 已列出 `arm64-v8a`、`x86_64` 并配置 Chaquopy。检查本地项目目录中可读取的 **94 个 APK 文件**（含历史包和重复构建副本），未发现 `lib/<ABI>/libswu_android_ffi.so`。核查范围为当前源码、PR 和可读取的本地工件；历史 v1.1.4 APK（43,507,819 字节）仅作体积背景。[Android crate](https://github.com/Maximora-byte/swu-checkin/tree/8263c174a914c117f53028301978c41bac5f068a/crates/swu-android-ffi) · [Gradle 配置](https://github.com/Maximora-byte/swu-checkin/blob/8263c174a914c117f53028301978c41bac5f068a/android/app/build.gradle.kts) · [v2.4.1 发行工件](https://github.com/Maximora-byte/swu-checkin/releases/tag/v2.4.1)

| 待验收项 | 放行所需证据 |
| --- | --- |
| 产物与体积 | arm64-v8a、x86_64 各自的 APK（每 ABI ≤ 15 MiB）及通用包的字节数、SHA-256、原生库归档路径 |
| ELF 对齐 | 从上述 APK 解出两种架构的原生库，对每个 ELF 执行 `readelf -lW`，逐个确认所有 `PT_LOAD` 的 `p_align >= 0x4000` |
| 原型运行 | 在现有 Kotlin 壳内运行合成输入的 Rust 函数与回调，记录 APK 标识、ABI、设备或模拟器页大小与回调结果 |

复核时须关联包含测试代码的提交、各平台实际运行的工件哈希、完整指标及原生验收记录。
