# macOS 桌面预览版（`v3.1.0` Rust 原生版）

这是 MatchAll 维护的 macOS 15 Rust + Slint 手动桌面预览，项目版本 **3.1.0**。Apple Silicon 与 Intel 压缩包见 **[v3.1.0](https://github.com/Maximora-byte/swu-checkin/releases/tag/v3.1.0)**，文件名保留 `preview`。采用 `ad-hoc` 签名，没有 Developer ID 或苹果公证；即使所属 Release 为正式版，macOS 附件仍是预览，首次打开可能受 Gatekeeper 限制。它不创建后台任务或修改学校接口。见 [v3.1.0 版本说明](releases/v3.1.0.md)。

## 支持范围与交付

- **Slint `1.16.1` 中文原生窗口**（“关于”弹窗内置 `AboutSlint` 署名组件）直接调用 `swu-core` 与 `swu-ocr`，内置 **ONNX Runtime `1.23.2`（`libonnxruntime.dylib`）与 `ddddocr 1.6.1` 同源 OCR 资产**（包体 `≤ 35 MiB`），另同步提供独立无 OCR 命令行 tarball `swu-checkin-3.1.0-macos15-<arch>.tar.gz`（`≤ 6 MiB`）；
- 分别在 GitHub-hosted **macOS 15 arm64** 和 **macOS 15 Intel x86_64** runner 原生构建 `.app`，归档为保留符号链接的 ZIP；不是 universal2，也没有承诺 Rosetta 支持；
- 声明最低 macOS 15.0；产物为 **`ad-hoc` 签名**、没有 Apple Developer ID 签名或公证；
- 不提供自动签到或只读定时：`--scheduled` 在 macOS 严格退出码 `1`，不读取账号、不访问学校；
- macOS 桌面与 CLI 共用同一跨进程 `flock` 运行锁边界（自定义了不同 `SWUDK_LOCK_FILE` 的入口不在同一锁域）。

下载包会受到 macOS 安全检查。若系统阻止运行，请查看 [Apple 官方安全说明](https://support.apple.com/en-us/102445)。本项目**不提供**关闭 Gatekeeper、移除隔离属性或绕过警告的命令。

## 窗口操作与凭据

1. 打开只显示界面：不联网、不读取钥匙串、不自动登录或提交；
2. **常规账号密码模式**：输入账号和密码，默认仅保留在当前进程内存。点击“检测登录”或“只读检测”才访问学校服务；只读指不提交签到；
3. **内置应急授权入口（无浏览器依赖，令牌仅存进程内存）**：账号栏内置**「钉钉扫码登录」**、**「导入令牌/Cookie…」**与**「清除临时令牌」**：
   - **「钉钉扫码登录」**：纯 HTTPS 直连 `of.swu.edu.cn` 与钉钉长轮询，在 Slint 窗口内原生绘制锐利二维码并实时反馈扫码/确认状态（受服务端 `state` 生命周期限制，单次有效期 **120 秒**；超时或重扫可点击**「刷新二维码」**重新生成 `state` 和二维码），不依赖外部浏览器。
   - **「导入令牌/Cookie…」**：支持在 **`fighter-auth-token`** 与 **浏览器 CAS Cookie**（如 Safari 登录后复制的 `TGC` / `CASTGC` / `SESSION` / `JSESSIONID`）之间切换，输入框始终遮罩并在确认、取消或关闭弹窗时立即清空；程序绝不自动读取 Safari 等系统浏览器 Cookie 数据库，原始 Cookie 仅在内存一次性向 `https://of.swu.edu.cn/cas/login` 换取全新令牌后立即丢弃，绝不落盘或打印。
   - **仅限内存 `MemoryTokenStore` 与留空密码边界**：校验返回学号与当前输入学号一致后，macOS 仅将令牌保存在当前窗口进程的 **`MemoryTokenStore` 内存**中（**不写文件缓存，也不写入钥匙串，关闭应用即自动清除**）。导入成功后可**留空密码**执行**「只读检测」**、**「检测登录」**以及已人工确认的**「手动签到…」**（**「保存账号」**仍强制要求输入账号密码）。随时可点击**「清除临时令牌」**主动清空当前内存中的临时令牌。
   - **约 2 小时有效期与自动清除**：`fighter-auth-token` 服务端 TTL 较短（实测约 **2 小时**），仅作学校统一认证故障期的应急手动使用；若内存中的临时令牌失效（HTTP 401/403），**「只读检测」**与手动运行会自动清除过期缓存。
4. “手动签到…”每次先显示默认“否”的确认；只有本人确实在寝且符合规则才确认。重复点击与进行中关闭（包括 `Cmd+Q`）会被阻止并提示；
5. 如需跨次使用，主动点击“保存账号”，将账号和密码一起存入 macOS **默认文件型钥匙串**的加密 generic-password 项（service `io.github.maximora-byte.swu-checkin.desktop-preview`，account `desktop-credentials-v1`）；与原 Python 预览版共用同一条目；
6. 下次启动仍不读取账号。点击“读取已存账号”才请求钥匙串访问；系统可能要求解锁或授权。拒绝或取消时使用固定安全提示，不回退明文；
7. “清除已存账号…”确认后只删除本应用的钥匙串项，成功后清空窗口账号和内存令牌。删除 `.app` 不会自动删除钥匙串项或本地状态。

所有认证 token（含扫码与导入/Cookie 换取的临时令牌）**仅保存在当前窗口进程 `MemoryTokenStore` 内存**，不写 macOS 文件缓存或钥匙串（窗口关闭即清除）。读取本地状态只读 `~/Library/Application Support/SWUCheckin/status.json`。从旧 Python 预览版升级时，因代码签名 `ad-hoc` CDHash 变化可能触发系统重新询问钥匙串授权。

## 构建与离线验证

在目标架构的 macOS 15 上安装 Rust `1.89.0` 工具链后，从仓库根目录执行：

```bash
python3 scripts/rust/prepare_ocr_assets.py \
  --out-dir build/ocr --license-out build/ocr-LICENSE
SWU_OCR_LICENSE_FILE=build/ocr-LICENSE ./scripts/macos/build-rust.sh build/ocr
```

[`macos-desktop-rust.yml`](../.github/workflows/macos-desktop-rust.yml) 分别在 Apple Silicon 与 Intel macOS 15 runner 执行：工作区离线测试、合成 Keychain 写/读/删验证、OCR 资产 SHA-256 提取与 `BUILD-INFO.json` / `LICENSE-INVENTORY.json` 全量生成、`.app` 与独立 CLI 构建、Mach-O 架构与 `codesign --verify --deep --strict` 校验，以及 `--self-test`（真实加载 `libonnxruntime.dylib` 与模型运行合成推理）和拒绝 `--scheduled` 检查。

CI 冒烟测试不等同物理 Mac 干净标准用户验收，仍需人工在两种原生硬件上确认首次 Gatekeeper 提示、实体钥匙串授权交互、高 DPI 与中文字体显示。

## 官方依据

- [Apple TN3137: macOS Keychains](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains)
- [Apple SecItemAdd](https://developer.apple.com/documentation/security/secitemadd(_:_:))
- [Apple 公证说明](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)
- [ONNX Runtime 1.23.2 NuGet](https://www.nuget.org/packages/Microsoft.ML.OnnxRuntime/1.23.2) 与 [Slint 1.16.1](https://slint.dev/)
