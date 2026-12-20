<p align="center">
  <img src="assets/emberfall-logo.png" alt="SystemNNN-Emberfall" width="640">
</p>

# SystemNNN-Emberfall

在 Android 上运行使用 SystemNNN 制作的视觉小说。安装一个 APK，即可直接打开游戏，或把它作为 Tyranor-Next（TYN）的第三方模块从游戏库启动。

**Android 8.0 及以上 · ARM64**　[下载 0.9.1 播放器 APK](https://github.com/SIRENA-Core/SystemNNN-Emberfall/releases/tag/v0.9.1) · [播放器说明](platform/android/README.md) · [从源码构建](platform/android/BUILDING.md)

本页介绍 **0.9.1** 的源码功能。下载时请核对发布页上的版本号。[0.8.1 安装包](https://github.com/SIRENA-Core/SystemNNN-Emberfall/releases/tag/v0.8.1) 不包含下文的限帧设置和实时 FPS 面板。

移植作者 [PorisRora](https://github.com/PorisRora)

## 开始游戏

请自行准备并完整解压游戏。游戏根目录下应有 `spt/sys.spt`。保留原有的图片、音频、影片和配置目录。

**独立启动**　打开 Emberfall，点「选择游戏目录」，选中游戏根目录。按提示授予访问权限。

**从 TYN 启动**（以 1.84 为例）

1. 在「工具 → 模块管理」刷新列表，启用「SystemNNN-Emberfall」。装有多个同名模块时，只启用要使用的版本。
2. 在「游戏」页添加游戏根目录的**上一级目录**并扫描。目录已添加时，重新扫描即可。
3. 点开带有 `Plugin` 标记的游戏卡片，在「引擎设置」中调整全屏显示、帧率限制、阅读字号、EXE 解析器和调试模式。点右上角保存，再点「启动游戏」。这些设置仅用于当前游戏，独立启动时仍沿用播放器的偏好。

## 画面与操作

- **对白与触控**　点按可补完当前句。连续点按时，播放器等完整对白显示后再推进。支持自动播放、已读快进和历史回看。
- **显示与字号**　全屏显示保持原画面比例。剧情正文和行距可选 60%、85%、100% 或 115%，默认 85%。
- **帧率限制**　默认 `AUTO` 由系统调度，也可选 30、60、90 或 120 FPS。手动档只限制画面提交频率，剧情、音频和影片按各自的时钟运行。
- **调试模式**　左上角并排显示实时 FPS 和限帧档位。剧情中还可查看渲染后端、脚本位置和音频状态。静止画面没有新帧时，FPS 可以降至 0。

## 存档与迁移

存档位于实际运行的游戏目录下。换设备或切换播放器前，请先退出游戏，备份并复制**整个 `sav/` 目录**，以保留剧情槽位、已读、鉴赏解锁、跨周目进度和流程图数据。PC 与 Android 之间交换存档时，请使用相同游戏和脚本版本。

- 手动存档和快存使用游戏原有槽位。手机端自动生成台词摘要，快存成功后显示提示。
- 全局档按游戏使用 `sysfile.sav`、`sysfile2.sav` 或 `sysfile3.sav`。部分游戏还需要配套的子目录和扩展数据。
- 启动时优先读取 `init2/` 或 `init/` 下的 `emberfall-system.cfg`。首次缺少配置时，播放器默认启用 EXE 解析器，并用游戏文件补齐存档布局信息。切换解析器开关不会覆盖已有配置。
- 如果启动时提示 EXT 解析失败，可点「重新生成配置」。TYN 内置接入还可在单游戏引擎设置中查看配置详情，第三方模块的设置页只提供开关和选项。

## 移植测试游戏

在 MuMu（Android 15，ARM64 转译）上用 [0.9.1](https://github.com/SIRENA-Core/SystemNNN-Emberfall/tree/1f900a42df484dbd31910db766ea0a967c951b88) 的插件快进 **10 款游戏、11 套安装**，逐项对照同版桌面内核。510 项结果一致，包括 463 次脚本退出、43 次返回流程图、3 次返回章节地图和 1 个接续存档点。多条路线可能到达同一结局。

| 测试游戏 | 检查项 | 主要覆盖 |
| --- | ---: | --- |
| 魔法少女消耗战线 死终Ω神盾 | 20 | 简体、繁体各 10 条选择序列 |
| 鏖殺ノ乙女 | 7 | 四段剧情、错选和超时后返回地图、通关后章节回放 |
| 獄淫の尖塔 | 46 | 14 个角色结局、9 个提前出口及补充分支 |
| サイノガミ ～破滅も来るべき事柄も、望めば手中～ | 63 | 主线、赠礼、通关后小游戏 |
| 劣等 | 64 | 六次二选一的全部组合 |
| EXTRAVAGANZA ～蟲狂編～ | 92 | 首周目 90 种选择组合，另连续通关两次验证解锁 |
| ク・リトル・リトル ～魔女の使役る、蟲神の触手～ | 14 | 14 个结局标记及两个附加剧情段 |
| 魔法美少女まじかる☆萌えりんS | 45 | 初周路线、多周目解锁、追加角色和番外 |
| MinDeaD BlooD ～支配者の為の狂死曲～ | 77 | 日期与地图、跨周目分支、28 组战斗结果 |
| EXTRAVAGANZA ～蟲愛でる少女～（虫爱少女 Ver 1.10） | 82 | 30 个编号结局、8 个坏结局、流程图和附加内容 |

另在模拟器的播放器界面逐套从结尾附近读档，确认对白显示、返回标题和全局档写回。重新读取 11 份全局档后，抽查的 52 句均保留已读标记。《蟲狂編》通关后解锁的 31 段回想也逐段跑完。

这轮快进未穷举地图日程和随机牌局，也未逐段验证影片播放或测量手机真机性能。《鎖のカンケイ》曾在早期桌面测试中跑到脚本结束，未参加本轮复测。

## 构建与接入

TYN 内置 SystemNNN 引擎使用本仓库 GitHub Release 发布的 ARM64 单库 `libsystemnnn.so`（静态 FFmpeg、`arm64-v8a`、API 26）。维护者通过 [Native single-library runtime 工作流](.github/workflows/native-runtime.yml) 手动构建、验证并按需发布，附件固定为 `libsystemnnn.so`、`SHA256SUMS` 与 `runtime.md`；TYN 在 Gradle 构建时按固定版本下载并校验。过程与验证记录见[单库发行实施记录](docs/native-runtime-release.md)与 [TYN 内置接入](platform/android/tyn/README.md)。官方 TYN 接入不再从签名 APK 提取运行库。

本地播放器与调试 APK 仍由 `platform/android/build_player.py` 构建：默认 C++，Linux/macOS 上传入 `--native rust` 构建 wgpu GPU 版（设备不支持时回退软件渲染）。构建、验证及 Rust/wgpu 改造资料见 [Android 构建说明](platform/android/BUILDING.md) · [Rust/wgpu 改造方案](docs/rust-wgpu-migration-plan.md) · [阶段报告](docs/phase-reports/)。

## 来源与许可

原版 [SystemNNN](https://github.com/tinyan/SystemNNN) 由 tinyan 开发。Emberfall 自有代码采用 [GPL-2.0-only](LICENSE)，随包第三方组件按[各自的许可](THIRD_PARTY_NOTICES.md)分发。
