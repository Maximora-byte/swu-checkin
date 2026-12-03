# M1 门禁实测报告

**结论：NO-GO，待人工实机复核。** 本轮完成无 OCR 原生包、完整依赖审计、Android 双 ABI 回调原型和桌面工件核验。生产签到提交、登录验证码的自动识别、含 OCR 全包、首次推理和 50 图对照仍未验收。人工复核表也尚未签收。保留 Hard Gate 1，不切换生产默认发行物，不进入 Phase 4–7。

核验日期为 2026-12-03（Asia/Shanghai）。以下各线按各自真实提交和已构建的工件记录；它们分属不同的候选 PR，尚无涵盖三线的单一集成发行版本。[门禁计划](../plans/2026-12-02-rust-workspace-refactor.md)

## 基础栈与依赖策略

| 已合入 | main 合并提交 | 核验 |
| --- | --- | --- |
| [#95](https://github.com/Maximora-byte/swu-checkin/pull/95) | `19f01cbd5d18bb58d9f4e5ea37068fe0ebcd41c4` | 两个文件的 0600 在原子替换前设置；移除替换后按路径修改权限。 |
| [#96](https://github.com/Maximora-byte/swu-checkin/pull/96) | `9b5ce23c7e6f687d54f0bfe24449228f480614a6` | 同步 `pin-project-lite 0.2.19`；发送前认领标记及超时隔离。 |
| [#97](https://github.com/Maximora-byte/swu-checkin/pull/97) | `9fcbd5ae7e650200c9d2eeb43436b483265f9190` | 空状态路径回退、存储错误展示、Windows 大小写别名与显式 .exe 差分。 |

三次合并均在各自最终提交的 Linux、Windows 与汇总 CI 通过后进行。#99 在联网阶段获取 RustSec DB，再运行完整 `cargo deny --frozen check`。修改前命中 RUSTSEC-2026-0543（chrono）和 RUSTSEC-2026-0555（chrono-tz），均为停止维护通告。M1 的请假区间、公开可注入时钟和上海时区文件格式跨 crate 使用 chrono 类型；整体替换需要迁移调用方及兼容性复验。本轮仅对这两个 ID 记录例外，维持 yanked = deny 及其他漏洞、许可和来源门禁。基于 #102 的完整检查四项通过。Linux 复验所用 RustSec DB 为 `95ffa3a6ea9f8b8b614bc6c85eff2937f9cc758b`。[审计 PR](https://github.com/Maximora-byte/swu-checkin/pull/99)


附带检查中复现了主线通知私有目录首次并发创建的竞态。独立修复将再次确认目录身份，并保留悬空符号链接和重叠目录拒绝逻辑；修复前第 34 轮复现，修复后 5,000 轮、每轮 8 个竞争者通过。该修复尚待单独评审，没有把其他提交的成功结果当作本轮二进制的修复证明。[#103](https://github.com/Maximora-byte/swu-checkin/pull/103)

## 无 OCR 原生包与 CLI

构建对象为 [#102](https://github.com/Maximora-byte/swu-checkin/pull/102) 的 `5c8c0637ac3c651e26053bfabd8612dee5df18e9`，Rust 1.89.0，release、locked、no-default-features。下表数值来自实际下载的 GitHub 工件内层包；逐项核对了 BUILD-INFO 和 SHA256SUMS。解包字节仅计普通文件，Linux 符号链接另验。所有包包含许可证库存与文本；Linux 另含通知入口及独立 systemd 模板。原有 Python 工作流与发行入口保持原状。[构建和工件下载](https://github.com/Maximora-byte/swu-checkin/actions/runs/47036954211)

| 平台 | 压缩字节 / 算法 | 解包字节 | 二进制字节 | 最高 GLIBC | ≤ 6 MiB 压缩预算 |
| --- | ---: | ---: | ---: | --- | --- |
| Windows x64 | 2,619,227 / ZIP Deflate 9 | 7,120,096 | 5,840,896 | 不适用 | 通过 |
| Linux x64 | 2,401,900 / PAX tar + gzip level 9 | 8,314,509 | 7,020,208 | 2.28 | 通过 |
| Linux arm64 | 2,317,864 / PAX tar + gzip level 9 | 7,700,054 | 6,405,752 | 2.28 | 通过 |

| 工件 | 内层包 SHA-256 | 可执行文件 SHA-256 |
| --- | --- | --- |
| Windows x64 | `347ff12b114e5dd07d52b931abb4ee783b33230772457804d09cdb2cff8cf46a` | `8f28cb725e15f5998e026a755ea1f60113233ad1726ac2cc2b8085189e572101` |
| Linux x64 | `b62d526a533f64f60345746427c3d053f51b4784ec9d818ebc901be72550fdb6` | `ddc3263d31fe60444fe18241f78eb84d700e1884c0cddd6898dc90a6bb1dfba7` |
| Linux arm64 | `ee189332edee2331082d72cfaa4b32ac20d8e4837a6affe322263a04ea942161` | `ca6c375672451e170b1b78c265ca0dcdcd986172f6b2260e7b6f30f6724cc962` |

两个 Linux 架构均在两个独立干净检出中以 zig 0.13.0、cargo-zigbuild 0.20.1 指向 glibc 2.28 重建，内层包与 CI 下载件逐字节一致。每包 258 个普通文件、1 个相对符号链接，257 项 SHA-256 和 149 项 crate 许可记录均已核对。Windows 本地相同工具链连续两次生成相同 ZIP，但本机与 hosted runner 的包并非逐字节相同；Windows 表格和以下测量均对应可下载的 CI 版本。

| 实际运行平台 | `status --file missing.json` 七次耗时（ms） | 中位 | 峰值内存最大值 |
| --- | --- | ---: | ---: |
| Windows x64，CI 包解出的 exe | 238.7816、6.7969、7.6508、7.9535、7.5466、7.2731、6.6139 | 7.5466 ms | 6,819,840 B，峰值工作集 |
| Linux x64，解包 ELF | 12.578291、1.595559、1.462693、1.454967、1.052053、1.164452、1.535086 | 1.462693 ms | 6,056 KiB，峰值 RSS |
| Linux arm64 | 已核验 ELF 架构和符号；未在原生 arm64 宿主计时 | 待测 | 待测 |

每次为单独进程并校验状态命令输出。Windows 用高分辨率墙钟及 Win32 GetProcessMemoryInfo，Linux 用 posix_spawn、CLOCK_MONOTONIC_RAW 与 wait4。在解压/校验后运行，未清系统缓存；每组首个值都不是可证明的磁盘冷启动。

已接入基于用户已有授权会话的 setup、doctor、probe、import-token、clear-token；服务端学生身份与请求账号不符时不进行后续业务读取。Linux admin 显式写入受限配置，通知定时器使用独立单元；测试使用临时路径与模拟 systemctl。生产 run 保留只读保护和抢锁行为，未接入位置替代提交。测试专用 `--contract-offline-version` 与 `SWU_CONTRACT_URL` 均受 `contract-offline` 编译特性约束。无该特性的发行可执行文件通过字符串排除检查。Python 与启用特性的 Rust CLI 在 Windows/Linux 的 8 个回环契约场景通过；无生产写入。真实 CLI 跨语言锁忙时退出 0 且 stdout 为空；status.json 与 auth-token-cache 双向互读已在对应平台复验。

## ORT 供应链及未完成的 OCR 验收

[#100](https://github.com/Maximora-byte/swu-checkin/pull/100) 的 `cb999e6f14473e12b1364f7ea16192fef39b0412` 锁定官方 NuGet 的 Microsoft.ML.OnnxRuntime 1.23.2。本轮重新下载、校验整包及五个 ZIP 成员，完整包为 123,371,574 B，SHA-256 为 `25fe172f7fcdf34f2b5b02c8b997f6b88abc282956849d4af4335af23d0c4e4a`。对照 manifest 可用 `python scripts/ci/verify_ort_manifest.py <本地nupkg>` 复验。依赖树检查覆盖独立通知、Android FFI、无默认特性的 CLI 及非桌面 crate 的 Slint 隔离。[官方包](https://www.nuget.org/packages/Microsoft.ML.OnnxRuntime/1.23.2)

| 包内文件 | 解压字节 | SHA-256 | 实测最高 GLIBC |
| --- | ---: | --- | --- |
| `runtimes/win-x64/native/onnxruntime.dll` | 14,186,016 | `dec964ab1ee36cc9b0ae247d13b376627992fc57dec0454354017ab8fd84f1ea` | 不适用 |
| `runtimes/linux-x64/native/libonnxruntime.so` | 22,326,072 | `13ab8084954fa4a47c777880180b90810d6020f021441395712b48a75b74c68b` | 2.27 |
| `runtimes/linux-arm64/native/libonnxruntime.so` | 18,693,384 | `648ffa64fbe027ae27139109410900cf776a030dec2dbbac51053318cc44c286` | 2.27 |
| `runtimes/osx-arm64/native/libonnxruntime.dylib` | 35,138,784 | `d306d2bc768540766c7ed8a1e0ff05d2870c77a934ebeee4a7bafa1b732ef299` | 不适用 |
| `runtimes/osx-x64/native/libonnxruntime.dylib` | 39,742,608 | `8c9c78de65ea3786f987c0d980e9c1b13a3a5fbc6b3e2965ba05b450e6e4c054` | 不适用 |

两份 Linux 库均用 readelf --version-info -W 在实际解包文件上检查。未实现学校登录验证码的自动识别和生产接线，未生成含模型及运行库的 Win/Linux OCR 完整包。50 图一致率、首次推理含加载耗时、峰值内存和 25 MiB 包体预算均无可验收数据。

## Android 双 ABI UniFFI 原型

采用独立的 Gradle 原型模块，保持现有 Chaquopy 构建与正式包名。以下实测来自 [#101](https://github.com/Maximora-byte/swu-checkin/pull/101) 的 GitHub CI 完整下载工件，提交 `f28843f8dde8495eca1aeb4776c18f9bf352773e`。表中字段按 APK 文件字节计；调试签名和宿主工具链会影响不同构建的 APK 摘要。三种 APK 的 .so 均以 ZIP_STORED 存放，原生库路径、字节及 16 KiB ZIP 对齐均已核查。本原型仅使用合成输入。[下载三种 APK、ELF 清单和 readelf 输出](https://github.com/Maximora-byte/swu-checkin/actions/runs/47038118835/artifacts/15687291925)

| APK | 字节 | SHA-256 | 结果 |
| --- | ---: | --- | --- |
| arm64-v8a | 11515475 | `8e1ac6ff61852453bdc3cd851ba4a0205e9d844dde192d072231bd8d4f71e265` | ≤ 15 MiB，通过 |
| x86_64 | 11494442 | `2044baa8752e1cafdee25471f23e9d3295493d3943bf111605b8e5b24e04e7cc` | ≤ 15 MiB，通过 |
| universal | 12068128 | `a506feee2c38fb0f98894b48d312c730e87c9ec81ab66b6b9ee700fc9bd75c59` | 通用包单列 |

| APK 中的 ELF | 解压字节 | SHA-256 | readelf -lW 各 PT_LOAD 的 p_align |
| --- | ---: | --- | --- |
| `lib/arm64-v8a/libswu_android_ffi.so` | 362024 | `bd636c2faca500c36693a2ae76664a4122a539fc2d9748451f2296c544d50b6e` | 0x4000 / 0x4000 / 0x4000 / 0x4000 |
| `lib/x86_64/libswu_android_ffi.so` | 390152 | `92d36137c5c6a05465a1a61fcd6e1df0535ec461b24527469bb139247d3bb61a` | 0x4000 / 0x4000 / 0x4000 / 0x4000 |

CI 的 device 作业从构建作业下载同一批 APK，安装 x86_64 单 ABI APK，在 API 35 模拟器运行 Compose 仪器测试，实测系统页大小 16,384 B。Kotlin 将人工输入的合成字符串传回 Rust，仪器输出 `probe=ok kotlin_callback=ok abi=x86_64 page_bytes=16384`、`OK (1 test)`。arm64-v8a 的 APK 和 ELF 已测量，未据此推断 arm64 实机运行结果。同提交本机亦独立通过一次回调。[APK、16 KiB 对齐清单及仪器测试输出](https://github.com/Maximora-byte/swu-checkin/actions/runs/47038118835/artifacts/15688002099)

本轮重新从 v2.4.1 Release 下载 v1.1.4 通用 APK：43,507,819 B，SHA-256 为 `56f95938e2395a9e80092c51ea80a6effa5df1ccda09c482a4314231d6899eee`。两个通用包均按实际下载/构建文件比较；原型仅覆盖合成流程，不能据此推断正式 Android 客户端的最终包体。[历史发行](https://github.com/Maximora-byte/swu-checkin/releases/tag/v2.4.1)

工作区与隔离的宿主绑定生成工具都执行完整冻结审计；按本轮批准仅为 8 个 UniFFI 0.29.5 包引入精确 MPL-2.0 例外，未进行全局放行。

## 桌面样机下载与人工实机复核

[#93](https://github.com/Maximora-byte/swu-checkin/pull/93) 的两个下载工件来自同一提交 `d96aaecbac36e28b3f9fe797b613ac2f50ef03be`。两个原生 runner 的 release 构建、解包后的 `--smoke-check` 和完整冻结依赖审计均退出 0。另从 GitHub 下载外层工件，重新核对归档、架构和二进制哈希。[两平台构建及审计日志](https://github.com/Maximora-byte/swu-checkin/actions/runs/47037302061)

| 下载工件 | 解包后二进制（字节 / SHA-256） | 内层归档（字节 / SHA-256） |
| --- | --- | --- |
| [Windows x64](https://github.com/Maximora-byte/swu-checkin/actions/runs/47037302061/artifacts/15686034283) | 7,027,712 / `fd99db3eff67f864791b9bd89e4875297221765c0fe91a2051a3a7cc4534adef` | ZIP Deflate，2,886,064 / `fe4aab16e8a9fdfe3ddbcf49e87d7f148d8eb81d4cfec5d994bb51743039e54e` |
| [macOS 15 arm64](https://github.com/Maximora-byte/swu-checkin/actions/runs/47037302061/artifacts/15686314055) | 6,506,224 / `294bec3f0152c6cb79b6f89b215dac72faf86842baf930231468ee04bfc794a1` | tar.gz，3,019,541 / `322ea1f7717560510883bbb94eb2d979802418b3a1113a1a37421deead95c6c2` |

先解开下载的 GitHub ZIP，再解开内层归档。Windows 运行 `swu-desktop-spike.exe`，Mac 运行 `./swu-desktop-spike`。只使用虚构文字。GitHub 工件保留期为 30 天；工件到期后可按同一提交的 README 本地构建并重新记录哈希。[下载、校验与运行步骤](https://github.com/Maximora-byte/swu-checkin/blob/d96aaecbac36e28b3f9fe797b613ac2f50ef03be/crates/swu-desktop-spike/README.md)

| 实机检查 | Windows 10/11 x64 | macOS 15 arm64 |
| --- | --- | --- |
| 拼音 IME 预编辑、候选窗跟随和最终上屏 | ☐ 微软拼音 | ☐ 系统拼音 |
| 中文字体、文本选择、复制和粘贴 | ☐ | ☐ |
| Tab 顺序、Enter 确认、Esc 取消和焦点回归 | ☐ | ☐ |
| 100%、150%、200% 缩放下布局与弹窗定位 | ☐ 三档 | ☐ 三档 |
| 控件名称、值、选中状态、弹窗和关于署名可读 | ☐ Narrator | ☐ VoiceOver |

复核人应记录设备、系统版本、缩放、输入法/读屏软件、工件 SHA 和异常。人工项未签收；自动化未覆盖的含 OCR 发行与生产提交项亦保留。**Hard Gate 1 不放行。**
