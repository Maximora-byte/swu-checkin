# Android UniFFI 本地回调样机

使用与现有 Android 应用相同的 Kotlin/Compose 工程和 `SwuTheme`，以独立 application ID `io.github.maximorabyte.swucheckin.spike` 安装。普通 Gradle 构建继续包含原来的 `:app`。只有传入 `-PuniffiSpike=true` 才装配 `:uniffi-spike`，APK 使用调试签名。

打开样机后，界面显示 Rust `swu-core` 提供的离线状态文字。点击“开始本地测试”，Rust 在工作线程调用 Kotlin 的 `ManualTextBroker`，界面显示提示并接收手动输入。输入 `OK` 后由 Rust 返回确认结果。等待答复最多 60 秒，关闭页面可结束等待。应用没有网络权限、账号存储、Chaquopy 或 CPython。

## 构建和验证

准备 JDK 17、Android SDK 36、build-tools 35.0.0、NDK r28c（28.2.13676358）、Python 3 和 Rust 1.89.0。将 `ANDROID_HOME` 指向 Android SDK，非默认 NDK 路径通过 `ANDROID_NDK_HOME` 指定。在仓库根目录执行：

```sh
rustup toolchain install 1.89.0 --profile minimal
rustup target add --toolchain 1.89.0 aarch64-linux-android x86_64-linux-android
cargo install --locked --version 4.1.2 cargo-ndk
python android/uniffi-spike/verify.py build
python android/uniffi-spike/verify.py verify
python android/uniffi-spike/verify.py instrument --serial emulator-5554
```

最后一条需要 API 35 的 16 KiB arm64 或 x86_64 设备。Linux CI 使用 `system-images;android-35;google_apis_ps16k;x86_64`。仪器测试操作实际 Compose 输入框，触发 Rust → Kotlin → Rust 回调，并把 ABI、页大小和成功状态附在该次 instrumentation 输出中。

应用 APK、测试 APK 和 `build/reports/spike/` 可从 [Android UniFFI spike 检查](https://github.com/Maximora-byte/swu-checkin/actions/workflows/android-uniffi-spike.yml) 下载。同一次构建的 `apk-evidence.json` 逐一列出三个 APK 的精确大小和 SHA-256、APK 内的 ELF 路径、大小、SHA-256 及每个 `PT_LOAD` 的对齐。保留两个 ABI 的 `llvm-readelf -lW` 输出和绑定到实装 split APK 哈希的 `instrumentation.txt`。调试签名、宿主工具及提交可能影响 APK 哈希，应按单次工件核验。原 v1.1.4 通用 APK 为 43,507,819 字节；当前通用包可单列对照，两个分 ABI 包分别验证 ≤ 15 MiB。[历史发行页](https://github.com/Maximora-byte/swu-checkin/releases/tag/v2.4.1)

## 依赖与许可

Android 库与 Kotlin 代码生成器分别使用各自的 `Cargo.lock`。构建脚本从相同 Rust 源码的未剥离宿主库生成绑定，APK 仅打包分 ABI 的 release 原生库。宿主工具位于 `bindgen/` 独立 Cargo 工作区，`uniffi_bindgen` 和 `uniffi_udl` 只用于生成代码。UniFFI 例外逐包锁定为 0.29.5 / MPL-2.0；应用的 `assets/licenses/` 随附上游许可文本、对应源码版本及 JNA/原生派发库的归属。
