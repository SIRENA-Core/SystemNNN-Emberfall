<p align="center">
  <img src="assets/emberfall-logo.png" alt="SystemNNN-Emberfall" width="640">
</p>

# SystemNNN-Emberfall

面向 Android 的 SystemNNN 引擎移植，让手机运行使用 SystemNNN 制作的视觉小说。独立 APK 可以直接打开，也可以作为 Tyranor-Next 的第三方模块启动。另支持内置引擎接入。

**移植作者：[PorisRora](https://github.com/PorisRora)**

- C++ 内核负责剧情脚本、图层、特效和音频；Android 原生库由 Rust 胶水层（JNI 薄跳板、安全 C ABI 封装）产出，呈现与合成由 wgpu 逐步接管，失败自动回退软件路径。
- 按游戏自身配置呈现标题、对话、菜单、存读档和鉴赏界面。
- 支持触屏操作、自动播放、已读快进、历史回看。剧情正文可选 60%、85%、100% 和 115%，默认 85%。
- 独立播放器和 TYN 第三方模块提供帧率限制。默认 `AUTO` 由系统调度，也可以选择 30、60、90 或 120 FPS。
- 存档保存在游戏目录的 `sav` 中，使用原版槽位并自动生成台词摘要。标题的读取按钮按游戏配置判断无存档时是否禁用。
- 游戏存档格式首次解析后保存在 `init2` 或 `init` 的 `emberfall-system.cfg`。TYN 内置版可在引擎设置中查看并重新生成，独立 APK 可在 EXT 解析失败时重新生成。

## 下载与使用

从 [Releases](https://github.com/PorisRora/SystemNNN-Emberfall/releases/latest) 下载 APK。需要 **Android 8.0+、ARM64** 设备。

安装后选择包含 `spt/sys.spt` 的已解压游戏目录即可。游戏资源需自行提供，兼容程度因游戏版本而异。

[播放器说明](platform/android/README.md) · [构建说明](platform/android/BUILDING.md) · [TYN 接入说明](platform/android/tyn/README.md) · [Rust/wgpu 改造方案](docs/rust-wgpu-migration-plan.md) · [阶段报告](docs/phase-reports/)

## 移植测试游戏

- 《魔法少女消耗战线 死终Ω神盾》（简体版、繁体版）
- 《鏖殺ノ乙女》
- 《獄淫の尖塔》
- 《サイノガミ ～破滅も来るべき事柄も、望めば手中～》
- 《劣等》
- 《EXTRAVAGANZA ～蟲狂編～》
- 《ク・リトル・リトル ～魔女の使役る、蟲神の触手～》
- 《魔法美少女まじかる☆萌えりんS》
- 《鎖のカンケイ》
- 《MinDeaD BlooD ～支配者の為の狂死曲～》
- 《EXTRAVAGANZA ～蟲愛でる少女～》（虫爱少女 Ver 1.10）

以上 12 套安装均在桌面测试工具中至少运行过一条路线至原版脚本结束。Android 专项抽测覆盖启动、菜单、存读档、影片和鉴赏。MinDeaD BlooD 与虫爱少女使用原版脚本作为测试输入。

## 来源

原版 SystemNNN 由 tinyan 开发。Emberfall 自有代码采用 GPL-2.0-only，随包第三方组件按各自许可分发。 [原版 SystemNNN](https://github.com/tinyan/SystemNNN) · [GPL-2.0 许可证](LICENSE) · [第三方声明](THIRD_PARTY_NOTICES.md)
