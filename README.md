<div align="center">

<img src="docs/logo.png" alt="" width="82">

# super-airpods

简体中文 · [English (upstream guide)](README.en.md)

**在 Windows 上开盒看电量，点一下托盘就能调音量、切换降噪。**

[下载安装包](https://github.com/Liu223344/super-airpods/releases/download/0.5.8/wair-pods-Setup.exe) · [版本说明与校验值](https://github.com/Liu223344/super-airpods/releases/latest) · [反馈问题](https://github.com/Liu223344/super-airpods/issues/new)

Windows 10 2004 及以上版本 / Windows 11 · x64 · GPL-3.0

</div>

> [!IMPORTANT]
> **安装前请确认你有备用输入设备。** 完整功能会更改兼容蓝牙适配器的驱动配置。部分用户反馈安装后蓝牙鼠标等外设无法连接。若日常只用蓝牙键鼠，建议先接上有线设备或准备好触控板。出现异常时请看[卸载与恢复](#卸载与恢复)。

## 从开盒到听歌

<p align="center">
  <img src="docs/zh/nearby.png" width="31%" alt="手动连接时，开盒即可查看左右耳和充电盒电量，并点击连接">
  <img src="docs/zh/connecting.png" width="31%" alt="连接过程中可点击正在连接按钮取消">
  <img src="docs/zh/quick.png" width="31%" alt="托盘快捷面板，含连接状态、三项电量、音量滑块和聆听模式">
</p>

| 操作 | 效果 |
| --- | --- |
| 展开电池详情 | 查看最近 1 小时或 24 小时的电量变化，悬停查看实测值。耳机持续放电并积累足够读数后可查看预计剩余续航 |
| 打开充电盒 | 查看左右耳和充电盒电量。关闭自动连接时可点「连接」，开启后自动尝试连接 |
| 点击「正在连接」 | 取消这次连接。连接成功时，原弹窗切换到控制面板并停留 5 秒 |
| 左键点击托盘图标 | 快捷面板从托盘位置弹出。再次点击图标或点击面板外部即可收起 |
| 拖动滑块 | 直接调节 Windows 系统音量，右侧同步显示百分比 |
| 点击圆形图标 | 切换耳机支持的聆听模式。耳机尚未佩戴时，按钮变暗并提示「需佩戴耳机」 |
| 点击绿色「已连接」 | 断开连接。未连接时，将鼠标移到状态按钮上可重新连接 |
| 右键点击托盘图标 | 选择「设置」打开完整界面 |

## 首次安装

1. 下载 [wair-pods-Setup.exe](https://github.com/Liu223344/super-airpods/releases/download/0.5.8/wair-pods-Setup.exe)。这是完整安装包，无需预装 WPods 或下载源码。安装包未签名，请核对下载来源及下方校验值。
2. 使用管理员权限运行安装向导。super-airpods 沿用旧版的安装标识，会覆盖已有版本。0.5.4 或更早的版本仍检查原项目，请手动下载并安装新版。
3. 按向导完成安装，如提示重启请重启。首次打开时阅读欢迎页，在 Windows 蓝牙设置中配对 AirPods。
4. 右键托盘图标进入「设置」，在 Windows 设置页找到「AirPods 充电盒弹窗」和「打开充电盒时连接」。想手动决定何时连接，就关闭后者并从弹窗点「连接」。

<details>
<summary>核对安装包 SHA-256</summary>

在安装包所在文件夹打开 PowerShell，运行以下命令。

```powershell
Get-FileHash .\wair-pods-Setup.exe -Algorithm SHA256
```

`0.5.8` 的校验值为

```text
65714d5567d94d3219a94665542e61d67e08f7af61d288cbfb621825f2674582
```

</details>

## 心率记录与悬浮窗

连接支持心率测量的 AirPods Pro 3，在「Windows 设置 → 心率」中开启测量。心率记录保存在本机。

- **查看趋势**。默认显示 00:00 至 24:00 的记录。鼠标移到曲线上，红色提示框会显示对应时间和心率，左上角始终保留最近一次测量值和时间。
- **跟随最新心率**。点击 ▶ 从全天切到最近 5 分钟，或沿用当前缩放范围。点击 ⏸ 暂停跟随，测量和记录继续进行。
- **查看其他时段**。用「−」「+」缩放时间轴，放大后拖动滑块或曲线即可回看。手动拖动会暂停跟随。
- **在屏幕上显示心率**。透明悬浮窗支持曲线加数字或仅数字，可调整位置、大小、颜色和置顶状态。

## 版本更新

已安装 0.5.5 或更高版本的用户可以在软件中检查更新，也可以下载本页的安装包覆盖安装。

从 0.5.5 开始，后台服务启动时检查一次，之后每 5 小时向 [Liu223344/super-airpods](https://github.com/Liu223344/super-airpods/releases) 查询最新正式版。也可以右键托盘图标，打开「设置 → Windows 设置 → 更新」，点击「检查更新」。

检查只读取版本信息。从 0.5.8 起，点击「下载更新」后可查看进度和百分比，点击圆环可取消下载。**下载完成后，只有点击「安装」才会开始安装。** 如果检查后安装包发生变化，需要重新确认。关闭提示、重启应用或重启电脑均不会自动安装。更新会短暂中断蓝牙，请避开通话或游戏。

## 更多设置

<p align="center">
  <img src="docs/zh/home.png" width="31%" alt="耳机主页，包含电量、聆听模式和麦克风选项">
  <img src="docs/zh/controls.png" width="31%" alt="控制页，包含耳机柄按压速度、按住时长和对话感知">
  <img src="docs/zh/mixer.png" width="31%" alt="混音器，包含输入和输出设备及各自音量">
</p>

从左到右依次为耳机主页、耳机柄控制和混音器。截图由程序的中文演示模式生成，电量、音量及设备名称均为示例。实际选项取决于耳机型号、固件和电脑蓝牙适配器。

## 兼容性与常见问题

**AirPods 2、Pro 和 Max 能用吗？**

项目支持 AirPods、AirPods Pro 和 AirPods Max 系列的电量显示。AirPods 2 没有主动降噪，软件无法添加此功能。Max 使用头戴检测。各代机型的功能差异见[原项目兼容性说明](README.en.md#supported-airpods)。

**打游戏时能边听边开麦吗？**

AirPods Pro 2、Pro 3 和 AirPods 4 等支持立体声麦克风通道的型号，可在游戏里选择 `Headset (A2DP, …)` 作为输入。较早机型使用 Windows 免提通道时，开麦后播放声音可能变成单声道。要保持立体声，也可以将游戏输入改为电脑自带麦克风。

**Windows 能听歌，软件却显示控制未就绪？**

Windows 的音频连接和耳机控制通道可以处于不同状态。请按首页提示处理。

- **蓝牙已交回 Windows · B2**。后台服务在多次接管失败后切回了系统驱动。将双耳放回盒中并合盖，等 Windows 显示耳机断开。必要时点「重新检测耳机连接」。准备好有线鼠标或触控板，点「重新接管蓝牙适配器」并确认。切换驱动会让所有蓝牙设备短暂断开。等接管完成后再取出耳机连接。
- **Windows 已连接，控制未就绪**。如果有「重试控制连接」按钮，可单独重试耳机控制通道，无需断开音频。反馈问题时请附上显示的 AAP 错误码。
- **受限模式 · B3**。完整功能需要兼容的 USB 蓝牙适配器，包括部分内置型号。无需反复重新配对。

**为什么从 Windows 设置点连接后又断开？**

手动连接模式会尝试断开开盒前后约 5 秒内由其他程序发起的新连接。建议直接点击开盒弹窗里的「连接」。本版启动时还可能沿用旧版配置，重启后可再次确认设置。

**安装程序提示后台服务配置失败或错误 1115？**

请先保存提示框所列的安装日志。若日志中的 1115 是 [Windows 系统错误码](https://learn.microsoft.com/zh-cn/windows/win32/debug/system-error-codes--1000-1299-)，表示系统正在关机。请等 Windows 完整启动后再试。若蓝牙外设也出现异常，优先按下方方式恢复。提交 [Issue](https://github.com/Liu223344/super-airpods/issues/new) 时请附上耳机型号、Windows 版本、蓝牙适配器型号、错误代码及相关日志片段，并遮盖用户名、蓝牙地址等个人信息。

## 备份与还原心率记录

打开「Windows 设置 → 心率 → 心率记录」，点击「导出心率」保存全部日期的数据。CSV 文件包含日期、时间和每分钟心跳次数（Date,Time,BPM），未经加密，请保存在应用目录以外的安全位置。点击「导入心率」可合并备份，重复导入同一份文件不会增加重复记录。

有记录时，交互式卸载会先询问是否导出。选择「取消」或导出失败会停止卸载。

## 卸载与恢复

安装程序包含客户端、后台服务和 USBip 组件。在兼容设备上，后台服务通过 WinUSB 接管蓝牙适配器，再将它作为虚拟适配器交回 Windows。仅退出托盘程序不会撤销驱动配置。

1. 如果蓝牙键鼠失灵，先使用有线键鼠或触控板。
2. 在应用内打开「Windows 设置」，点击最下方的「卸载 super-airpods」，再点击「确认卸载」打开卸载向导。要保留心率记录，请在询问是否删除设置和记录时选择「否」。
3. 如果应用无法启动，打开 Windows「设置 → 应用 → 已安装的应用」（Windows 10 为「应用和功能」），找到 **super-airpods**（旧版为 **wair-pods**），选择「卸载」。卸载程序会尝试恢复 Windows 原有的蓝牙驱动。
4. 重启电脑并检查蓝牙。如果仍有异常，请记录设备管理器中的错误代码，并使用电脑厂商提供的对应型号蓝牙驱动进行修复。

## 从源码构建

使用 Windows x64、Rust stable MSVC 工具链和 Windows SDK。打包安装程序还需要 Inno Setup 6。详细依赖见[构建说明](README.en.md#building-from-source)。

```powershell
git clone https://github.com/Liu223344/super-airpods.git
Set-Location super-airpods
cargo build --locked
cargo test --locked
.\build.ps1
```

安装包输出到 `dist\super-airpods.exe`。复现旧版发布时，请先切换到标签 `0.5.8`，该版本输出 `wair-pods-Setup.exe`。

## 项目来源与许可

super-airpods 由 [Liu223344](https://github.com/Liu223344) 基于 [Yurcek/wair-pods](https://github.com/Yurcek/wair-pods) v0.5.4 定制，主要改动集中在托盘交互、弹窗动画和手动连接流程。感谢原作者及[各位贡献者](README.en.md)。本仓库独立维护，新版安装包名为 `super-airpods.exe`，同时提供内容相同的 `wair-pods-Setup.exe` 供旧版自动更新。

项目按 [GPL-3.0](LICENSE) 发布，第三方组件及许可见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)。本项目与 Apple Inc. 无隶属关系，未获其赞助或认可。AirPods 等商标归各自权利人所有。
