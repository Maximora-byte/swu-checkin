# Android 手动客户端（`2.0.3`）

Android 客户端已从 **Chaquopy/CPython 全面迁移至 Rust UniFFI 原生桥接（`crates/swu-android-ffi`）**，接入共享的 Rust `swu-core` 认证与签到核心。打开应用不会联网，也不会自动读取账号或签到。需要网络时由你主动点击查询、诊断或确认提交。

## 安装与使用

最低 Android 7.0 / API 24，仅支持 `arm64-v8a` 和 `x86_64` 的 64 位设备（双 ABI `libswu_android_ffi.so` 均按 16 KB ELF 页对齐构建）。开发者为 **MatchAll**，当前版本 **`2.0.3 / versionCode=14`**，正式 APK 为 `SWUCheckin-2.0.3-android.apk`，见 **[v3.1.1](https://github.com/Maximora-byte/swu-checkin/releases/tag/v3.1.1)**。正式包名 `io.github.maximorabyte.swucheckin`、持久证书与 `SecureAccountStore` 均保持连续，**可由旧版 `1.1.4` / `2.0.0` / `2.0.1` / `2.0.2` 同持久证书直接覆盖升级并保留既有加密保存账号**。

云端 [Android 工作流](https://github.com/Maximora-byte/swu-checkin/actions/workflows/android-feasibility.yml)继续提供保留 14 天的 debug 验证 artifact。`app-debug.apk` 使用 `.feasibility` 包名与临时 debug 证书，版本带 `-debug`；测试 APK 只供开发验收，日常使用不用安装。正式持久化签名发行包 `SWUCheckin-2.0.3-android.apk` 在受保护本机环境以 Rust release 剖面（禁用 `synthetic-test`）构筑并附带来源与验证报告，不由 CI debug artifact 自动冒充。

APK 内保留项目许可、Rust crate 版权原文（无 Chaquopy/Python/OCR/ONNX）、NDK/LLVM 与 Maven 依赖及逐文件许可清单；当前发行与校验见 [v3.1.1](releases/v3.1.1.md)，历史说明和验收文件保留原始来源。仓库不提交 APK、私钥或密码。

1. 安装后打开 **SWU 查寝**，输入校园账号和密码。
2. 点击 **查询今日状态**。出现验证码时，输入图片中的英文字母和数字；当前验证码与同一登录会话绑定，两分钟未填写会取消。
3. 查询显示待签到后，**手动签到**才可用。点击会显示确认框；勾选本人当前在寝并符合规定，再点击 **确认提交一次**。
4. 应用重新读取身份、请假和当前任务，提交一次并查询学校状态。只有服务端确认已签到，才显示成功。网络或数据异常时先重新查询，应用不会自动重发提交。

**只读诊断**显示登录、请假数据、账号身份、宿舍数据和签到查询是否通过，不调用提交接口。已有签到、请假中或没有任务时不会重复提交。修改账号或密码后，需要重新查询。

顶部日期按北京时间显示；页面保持前台跨过午夜、或从后台恢复时会刷新日期。日期刷新只读取本机时钟，不查询学校接口，也不提交签到。

学校返回的宿舍坐标不是真实 GPS，本应用不请求位置权限。技术提交成功不能证明本人在寝，请仅在本人在寝并符合学校规定时使用。没有自动签到、闹钟、开机广播、后台任务或通知功能。

## 账号与取消

默认不保存账号密码。开启 **记住账号** 后，下一次主动操作前使用 AndroidKeyStore 的 AES-256-GCM 加密保存到应用私有 `noBackupFilesDir`；随机 IV、认证标签和应用/格式绑定可检测修改。密钥不能导出，没有明文降级。令牌只保存在进程内存，并校验所属身份；账号或密码变化会清除旧会话。

**读取账号**由你主动触发；**清除账号**删除密钥、加密记录和会话。关闭保存选项也会删除加密记录。密码默认隐藏，眼睛按钮可临时显示；读取或清除账号、开始查询及重建页面会恢复隐藏。账号界面禁止系统截图/录屏，不把密码或验证码写入 Activity 保存状态、日志或错误消息。旋转屏幕保留当前进程内的输入与验证码；进程结束后未保存的输入消失。

验证码可取消；离开前台会取消正在等待的登录并阻止尚未发出的提交。已经发出的网络请求无法撤回，返回后请刷新查询学校状态。取消提示不会声称提交已经撤销。

密钥丢失、存储损坏或密文被修改时停止读取，不猜测或明文保存。清除旧账号后可重新输入。密码仍需要在应用进程内用于认证，密钥库加密并不代表应用运行期间没有明文内存。[官方密钥库说明](https://developer.android.com/privacy-and-security/keystore)、[AES-GCM 参数示例](https://developer.android.com/reference/android/security/keystore/KeyGenParameterSpec)。

## 开发与验收

构建命令与运行环境见 [Android 运行环境验收](android-feasibility.md)。release 使用正式包名 `io.github.maximorabyte.swucheckin`；debug 保留 `io.github.maximorabyte.swucheckin.feasibility`，两者可以共存。新正式包不是旧 debug 包的覆盖升级；账号密文与应用 ID/AAD、设备 Keystore 绑定，不自动复制或迁移。新包首次使用须重新输入账号，确认需要后再加密保存；旧包的账号可由用户在旧应用显式清除，验证器不会擅自删除。

debug CI 每个设备在首次安装、同版本覆盖、清数据三种状态下各运行十项 instrumentation：Rust/UniFFI 核心/存储/时区、公共 HTTPS、跨进程锁、诊断按钮与重建、加密/篡改/密钥丢失、验证码取消/超时/旧答复、完整人工操作流程，以及前台跨日、后台跨日恢复和设备时区不同的日期显示，共 30 项/行。日期测试注入合成时钟，不改设备时间。跨进程探针与 `synthetic-test` 钩子仅进入 debug 变体，release 构建脚本会强制校验 ELF 符号表中绝不含测试符号。

release 验收使用与应用相同持久证书的测试包，在一次性模拟器执行九项共享生产测试 × 三安装状态，另保存合成账号、覆盖安装后验证账号仍可解密，共 29 项/行。验证器拒绝已有正式包名或测试包的设备，测试不会处理用户现有账号。标准验收验证同版本、同证书重装和合成账号保持；0.1.2 另完成 0.1.1→0.1.2 的合成账号覆盖升级检查。不声称旧 debug 迁移、任意跨版本迁移或异机密钥恢复已完成。

两种变体的合成登录保留原 OAuth 检查，合成业务保留原签到核心；测试数据和替代传输仅在测试 APK，客户端 APK 不含测试账号或学校接口替代实现。最终候选测试结果须按实际包记录，下面 0.1.0 的历史通过数不用于证明新包通过。

设备验收脚本只操作本应用及测试包，并在卸载/清数据前检查已保存账号；发现账号或无法确认时拒绝继续。真实手机只收集本应用报告、环境检测页和 debug 专用合成界面预览，一次性模拟器才允许完整系统日志。完整首装/清数据测试只用于确认没有既存用户数据的合成安装；已有真实账号的手机只允许保持数据的覆盖升级和只读检查，不运行清数据或卸载。

最终发行 APK 的精确来源、SHA256、证书及测试记录见该版本发布页的 Android-ACCEPTANCE.json。2026-10-03，账号持有人自行在真机输入真实账号，反馈查询成功并显示“今日状态暂无签到任务”；这是只读人工反馈，不是自动测试或实际签到验证。16 KB 真机仍未验证。

### 持久签名构建与保管

Windows 本机准备好官方工具链后，在仓库根目录执行：

```powershell
./scripts/android/build-signed-preview.ps1 -IncludeTests
```

首次创建 RSA-4096 PKCS12，后续复用同一密钥；不允许缺失一半的密钥/密码记录时悄悄换钥。默认位于 `%LOCALAPPDATA%\SWUCheckin\ReleaseSigning\Android`：`preview.p12` 存储加密私钥，密码由当前 Windows 用户 DPAPI 保护，专用目录 ACL 限制当前用户和 SYSTEM。脚本通过进程环境暂时传递密码，结束后清理环境；不向日志、Git 或 PR 暴露秘密。公钥证书可公开，当前持久证书 SHA256 为 `77ad72b44323fa7917470442e21fb258b5b8bc8a367e87c83ba6fa22d08f811a`；实际 APK 必须再次匹配这一指纹。

发行密钥在仓库外受限 ACL 的本机 vault 中，签名脚本名 build-signed-preview.ps1 保留兼容性，仍可构建当前正式包。另用独立密码加密的 PKCS12 备份到维护者指定的离机 USB 盘，恢复不依赖原 Windows 用户 DPAPI；密码由本人在本机窗口输入并自行保存。恢复检查须实际用备份私钥签名并匹配公开证书；此检查不等于另一个物理电脑已验收。私钥、密码与备份目录不进入 CI、Git、PR 或 Releases，丢失原密钥不能靠换签名继续覆盖更新。见 [Android 官方签名说明](https://developer.android.com/studio/publish/app-signing)。

### 0.1.2-preview 界面更新验证状态

本节为 2026-10-03 该候选包的历史记录；随后发行的 1.0.0 以及真实只读查询反馈见上文。以下包哈希、测试和当时未完成项仅属于 0.1.2-preview。

新版生产候选在 API24 / 4 KB、API35 / 4 KB、API35 / 16 KB 三组官方 x86_64 模拟器各通过 20 项检查，共 60 项，三组均一次完成。另在 API35 / 4 KB 验证旧 0.1.1 到 0.1.2 覆盖升级后合成账号仍可解密。浅色、深色及 1.5 倍字号已检查，截图使用 debug 专用合成预览，不取消正式账号页的防截屏保护。

2026-10-03，同一持久签名生产包在 vivo V2405A（Android 16 / API36 / arm64-v8a / 4 KB）手机首装、覆盖安装、清数据和合成账号保持检查共 20 项一次通过。真机浅深色、大字号按钮、密码显隐及输入法已检查，原字号恢复，测试组件移除，旧验证应用未卸载或清数据。具体范围见 [真机验收清单](releases/android-0.1.2-physical-acceptance.json)；这不代表真实学校账号或 16 KB 真机已经验证。

生产 APK SHA256 为 `280c750adeb4c67485f0f03b1296d01bba4bf09896e8c4787d6011a8e0326a47`，来源 commit 为 `ed60fb577e50a0f9aa4db9df6d05c8592bbfbabc`；该候选包当时未公开为 Release APK。完整范围、原始报告哈希及后续限制见 [0.1.2 说明](releases/android-0.1.2-ui.md)与 [验收清单](releases/android-0.1.2-acceptance.json)。

### 0.1.1-preview 候选验证状态

以下记录属于此前 0.1.1 签名包，保留其原始来源和哈希，不作为 0.1.2 新界面的验收结果。新版单独记录在 [0.1.2 说明](releases/android-0.1.2-ui.md)。

最终生产 APK 来源为 PR #45 的可追溯分支 commit `f62e76f9e3940de830d5cbaee89516e00fdbe89b`，源码树 `7679ef1fcf86227cb0f768729d96e91aefb3d9cd`。运行环境页已修正旧的“此 APK 不能登录或签到”文案，明确仅此页面不登录或提交；共享核心、签名和依赖没有变化。最终包重新完整验收，后续文档补充不改写其内嵌来源。非调试生产 APK 与同持久证书测试包已在下列环境完成验收：

| 模拟器 | 实际页大小 | 首装 / 覆盖 / 清数据共享测试 | 合成账号保存 / 覆盖后解密 | 合计 |
| --- | ---: | --- | --- | ---: |
| 官方 API24 / x86_64 | 4096 | 6 / 6 / 6 passed | 1 / 1 passed | 20 |
| 官方 API35 / x86_64 | 4096 | 6 / 6 / 6 passed | 1 / 1 passed | 20 |
| 官方 API35 / x86_64 | 16384 | 6 / 6 / 6 passed | 1 / 1 passed | 20 |

本机生产验收共 **60 项通过**，未使用真实学校账号。前一 `cf1b69e` 候选的 API35/16 KB 首次尝试在清数据阶段遇到 `system_server` 输入法服务 `AdditionalSubtypeUtils` 空指针崩溃，应用收到 `DeadSystemException`，该次仍记失败；保留原报告后，系统恢复，同一 APK 从首次安装完整重跑 20 项通过。此前云端旧源码的 ART JIT 崩溃也保留，不把一次重跑当作所有设备稳定的证明。文案修订后的最终 APK 在三组环境均一次完成 20 项，无重跑；两个候选的 60 项分别记录，不合计为一份包的 120 项。

- 生产应用 SHA256：`ab5eaf7b1e4f1ee1183ade9667d95e557a237ff7d4f91f0b86ac563ce250994a`
- 对应测试包 SHA256：`838f6b188e9e3acee60e847089404a8e2221a14e1e6d21482f8aa99a37642153`
- 公开证书 SHA256：`77ad72b44323fa7917470442e21fb258b5b8bc8a367e87c83ba6fa22d08f811a`

最终包的逐行测试身份、报告摘要及字节哈希见 [最终 Android 验收清单](releases/v2.1.0-android-final-acceptance.json)，前一候选及失败见 [初次验收清单](releases/v2.1.0-acceptance.json)。初次工程候选的 [发布预检 37031347112](https://github.com/Maximora-byte/swu-checkin/actions/runs/37031347112) 的三组 debug 验证另为 63 项通过；debug 和生产包分别记录，不累计冒充同一 APK 的测试数。发行构建要求干净工作区，内嵌 `assets/BUILD-INFO.json` 记录精确 commit/tree、项目与 Android 版本、锁文件摘要；验证器反查所选源码，拒绝不一致。`verify_signed_apk.py` 还检查非 debuggable、实际许可、证书、全部 ELF LOAD 与 16 KB ZIP 对齐；signed 构建和 debug CI 核对 Maven runtime 依赖集。`verify_release_device.py` 执行上述 20 项/行，并将 instrumentation 非零退出视为失败，不因打印 OK 忽略。该 0.1.1 候选当时未公开为 Release APK。

### 2026-10-02 功能版验收记录

[PR #38](https://github.com/Maximora-byte/swu-checkin/pull/38) 已合并，`main` commit `783932b84437a8e3c2509f24cbb7aa28fec40250` 与验收源码树一致。本机与云端使用各自记录的 APK，业务流程只使用合成认证/学校传输；公共 HTTPS 是实际网络检查。

| 环境 | 实际页大小 | 七项测试 × 三种安装状态 |
| --- | ---: | ---: |
| vivo X200 Pro，Android 16 / API36，arm64-v8a | 4096 | 21 passed |
| 本机官方 API24，x86_64 | 4096 | 21 passed |
| 本机官方 API35，x86_64，小屏 320×640 / 160 dpi | 16384 | 21 passed |
| 云端官方 API24，x86_64 | 4096 | 21 passed |
| 云端官方 API35，x86_64 | 4096 | 21 passed |
| 云端官方 API35，x86_64 | 16384 | 21 passed |

本机共 63 项，[云端运行 37019008427](https://github.com/Maximora-byte/swu-checkin/actions/runs/37019008427) 共 63 项；主机 Android 回归 40 passed。lint 为 0 errors / 6 版本建议 warnings，两个 APK 通过 16 KB zipalign，138 个 ELF 库的 LOAD 对齐通过。云端 16 KB 初次运行的系统桌面 ANR 遮住界面验收，整项仍记为失败；保留证据后，同一包完整重跑通过。历史失败没有改写为成功，详见 PR。

- 本机应用 SHA256：`7f677a5fedc7193cbad5c2032dbca17d0d0331229ce6a9e6e65389c8881c3050`
- 本机测试包 SHA256：`35b0ce173dcdce79b57a21e67a9f824532e74176bae770ed9ee2bd1bd86dd99c`
- 云端应用 SHA256：`8e45db8ff150da14284deb9dfaeb98b6afff7be68c9276ef0ce961bff6a579b0`
- 云端测试包 SHA256：`c4bdbeef16ff3d02156b795a1447bb9499dd77bf95e463ceb10bffbad26bf741`

这些哈希只适用于历史 0.1.0-manual / `.feasibility` debug 构建；独立构建因工具链和临时签名可能不同。其许可缺失曾作为发布阻塞记录，新的许可与持久签名不能改变旧文件内容。在该 0.1.0 历史验收时，真实学校账号登录/实际签到、16 KB 真机和公开签名发布尚无证据；后续只读查询反馈与 1.0.0 分发以当前版本说明为准。
