# Android 视觉资源

应用标志与界面线条图标为本项目原创，使用项目 MIT 许可。

- `swu-checkin-icon.svg` 是可编辑的矢量预览：蓝色渐变底、暖白宿舍、灯光与确认标记。
- 导航与操作图标使用原生 VectorDrawable。首页的校园插画随 APK 打包，可离线显示。
- Android 24/25 使用放大的常规/圆形图标；Android 26+ 使用自适应图标；Android 33+ 提供单色主题图标。
- 图标中的宿舍是通用住宅符号，不使用学校校徽，也不表示学校官方应用。
- `DesignPreviewActivity` 仅存在于 debug 包，以合成账号和状态显示共用组件，不调用控制器或网络；正式包保留账号页防截屏保护。

首页插画为本项目生成的校园建筑意象。Android 与桌面端使用同一幅透明底原图的不同分辨率版本。

## 实际模拟器预览

![Android 浅色、深色及 200% 字号预览](ui-preview.png)

以下四张截图来自 Android API 35、4 KB 内存页模拟器上的 debug 合成预览。模拟器以 400 dpi 启动。手机截图为 1080×2400，横屏截图为 2400×1080。验收同时检查系统时钟与通知图标的间距、图标边界以及页面主操作的位置。[模拟器验证记录](https://github.com/Maximora-byte/swu-checkin/actions/runs/46629651135)

[浅色](previews/light-home.png) · [深色](previews/dark-home.png) · [200% 字号](previews/large-text.png) · [宽屏侧栏](previews/wide-home.png)
