# Android 视觉资源

应用标志与界面线条图标为本项目原创，使用项目 MIT 许可。

- `swu-checkin-icon.svg` 是可编辑的矢量预览：深绿底色、暖白宿舍、灯光与确认标记。
- 安装包使用 `app/src/main/res/` 中的原生 VectorDrawable，不加载网络图片或增加图标依赖。
- Android 24/25 使用放大的常规/圆形图标；Android 26+ 使用自适应图标；Android 33+ 提供单色主题图标。
- 图标中的宿舍是通用住宅符号，不使用学校校徽，也不表示学校官方应用。
- `DesignPreviewActivity` 仅存在于 debug 包，以合成账号和状态显示共用组件，不调用控制器或网络；正式包保留账号页防截屏保护。

## 实际模拟器预览

![浅色与深色界面](ui-preview.png)

截图来自 API 35、4 KB 内存页模拟器上的 debug 合成预览。手机截图为 1080×2400，横屏截图为 2400×1080。

[浅色](previews/light-home.png) · [深色](previews/dark-home.png) · [200% 字号](previews/large-text.png) · [宽屏侧栏](previews/wide-home.png)
