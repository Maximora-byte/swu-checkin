# macOS 桌面预览版（`v3.0.1` Rust 原生版）

这是 MatchAll 维护的 macOS 15 Rust + Slint 手动桌面预览，项目版本 **3.0.1**。Apple Silicon 与 Intel 压缩包见 **[v3.0.1](https://github.com/Maximora-byte/swu-checkin/releases/tag/v3.0.1)**，文件名保留 `preview`。采用 `ad-hoc` 签名，没有 Developer ID 或苹果公证；即使所属 Release 为正式版，macOS 附件仍是预览，首次打开可能受 Gatekeeper 限制。它不创建后台任务或修改学校接口。见 [v3.0.1 版本说明](releases/v3.0.1.md)。

## 支持范围与交付

- **Slint `1.16.1` 中文原生窗口**（“关于”弹窗内置 `AboutSlint` 署名组件）直接调用 `swu-core` 与 `swu-ocr`，内置 **ONNX Runtime `1.23.2`（`libonnxruntime.dylib`）与 `ddddocr 1.6.1` 同源 OCR 资产**（包体 `≤ 35 MiB`），另同步提供独立无 OCR 命令行 tarball `swu-checkin-3.0.1-macos15-<arch>.tar.gz`（`≤ 6 MiB`）；
- 分别在 GitHub-hosted **macOS 15 arm64** 和 **macOS 15 Intel x86_64** runner 原生构建 `.app`，归档为保留符号链接的 ZIP；不是 universal2，也没有承诺 Rosetta 支持；
- 声明最低 macOS 15.0；产物为 **`ad-hoc` 签名**、没有 Apple Developer ID 签名或公证；
- 不提供自动签到或只读定时：`--scheduled` 在 macOS 严格退出码 `1`，不读取账号、不访问学校；
- macOS 桌面与 CLI 共用同一跨进程 `flock` 运行锁边界（自定义了不同 `SWUDK_LOCK_FILE` 的入口不在同一锁域）。

下载包会受到 macOS 安全检查。若系统阻止运行，请查看 [Apple 官方安全说明](https://support.apple.com/en-us/102445)。本项目**不提供**关闭 Gatekeeper、移除隔离属性或绕过警告的命令。

## 窗口操作与凭据

1. 打开只显示界面：不联网、不读取钥匙串、不自动登录或提交；
2. 输入账号和密码，默认仅保留在当前进程内存。点击“检测登录”或“只读检测”才访问学校服务；只读指不提交签到；
3. “手动签到…”每次先显示默认“否”的确认；只有本人确实在寝且符合规则才确认。重复点击与进行中关闭（包括 `Cmd+Q`）会被阻止并提示；
4. 如需跨次使用，主动点击“保存账号”，将账号和密码一起存入 macOS **默认文件型钥匙串**的加密 generic-password 项（service `io.github.maximora-byte.swu-checkin.desktop-preview`，account `desktop-credentials-v1`）；与原 Python 预览版共用同一条目；
5. 下次启动仍不读取账号。点击“读取已存账号”才请求钥匙串访问；系统可能要求解锁或授权。拒绝或取消时使用固定安全提示，不回退明文；
6. “清除已存账号…”确认后只删除本应用的钥匙串项，成功后清空窗口账号和内存令牌。删除 `.app` 不会自动删除钥匙串项或本地状态。

在包含此功能的构建中，可先填写学号，再选择「导入授权令牌…」并粘贴自己已获授权的 `fighter-auth-token`。服务器核验学号一致后，可留空密码执行只读检测和诊断。导入本身不执行签到。

所有认证 token **仅保存在当前窗口进程内存**，不写 macOS 文件缓存或钥匙串。读取本地状态只读 `~/Library/Application Support/SWUCheckin/status.json`。从旧 Python 预览版升级时，因代码签名 `ad-hoc` CDHash 变化可能触发系统重新询问钥匙串授权。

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
