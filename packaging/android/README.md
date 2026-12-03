# Android 分发许可材料

`android/app/src/main/assets/licenses/` 会作为普通 Android assets 打进 debug 和 release APK。项目许可、UniFFI（MPL-2.0）、JNA（Apache-2.0）、libffi、Android NDK LLVM 编译器运行时通知，以及每一个静态链接到 `libswu_android_ffi.so` 的 Rust crate 上游原始许可与声明均保留原文。第三方组件沿用各自的许可。

`inventory.json` 是审核过的分发输入清单，记录原始来源、版本、文件 SHA-256，以及下列分发输入：

- 许可资产（项目许可、`NOTICE.txt`、`UniFFI-MPL-2.0.txt`、`JNA-NOTICE.txt`、`Apache-2.0.txt`、`libffi-LICENSE.txt`、`NDK-28-LLVM-NOTICE.txt`、`Kotlin*`、`AndroidX-LICENSE.txt`、`Maven/` 与 `Rust/`）。
- 实际链接到 `swu-android-ffi`（`aarch64-linux-android` 与 `x86_64-linux-android`，不含 `swu-ocr` 或 `slint`）的全部 Rust crate 元数据及许可文件映射。
- `arm64-v8a` 与 `x86_64` 两个 ABI 的第三方原生库精确字节哈希（`libandroidx.graphics.path.so`、`libjnidispatch.so`），以及从工作区源码构建的 `libswu_android_ffi.so` 记录（由 `verify_apk.py` 校验 64 位 ELF、16 KiB `PT_LOAD` 对齐与 OCR/合成钩子排除）。
- 实际 `releaseRuntimeClasspath` 的 Maven 坐标、POM 及归档哈希（含 `net.java.dev.jna:jna:5.17.0` 及不产生代码的平台/元数据组件）。

构建后验证实际 APK，校验器以仓库清单为信任来源，不接受 APK 自己重新填写的哈希：

```sh
python scripts/android/verify_apk.py android/app/build/outputs/apk/release/app-release.apk
```

在 `android/` 内导出 Gradle 的实际发行依赖并检查：

```sh
./gradlew :app:dependencies --configuration releaseRuntimeClasspath > runtime-dependencies.txt
python ../packaging/android/verify_maven_inventory.py runtime-dependencies.txt
```

更新依赖时，先检查实际 AAR、JAR 与 `cargo tree` / `cargo metadata` 中的原始许可及 LICENSE/NOTICE 原文，更新 `Rust/`、`Maven/`、`inventory.json` 与 `NOTICE.txt`，最后重新构建并运行两个门禁。
