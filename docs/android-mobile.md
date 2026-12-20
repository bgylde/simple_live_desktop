# Simple Live · Android 手机、平板与折叠屏开发版

与 [Android TV](android-tv.md) 共用 Gradle 工程、Rust 站点与存储绑定、[播放器](android-player.md)、[弹幕](android-danmaku.md)和[数据交换](android-sync.md)。手机界面用 Kotlin 和 Compose 实现，最低 API 24，画中画需 API 26 以上且系统允许。独立入口见 [MainActivity](../apps/android/app-mobile/src/main/java/org/simplelive/mobile/MainActivity.kt)。

## 本机构建与运行

按 [TV 构建说明](android-tv.md#本地构建)准备工具链，从仓库根目录执行。调试包的标识为 `com.simple_live.app.debug`。Release 使用 `com.simple_live.app`，支持[本地正式签名](android-notices.md#本地正式签名)，版本号和版本码由[两端共用的 Gradle 配置](../apps/android/gradle.properties)指定。新版与旧版 `com.xycz.simple_live` 独立安装，私有数据不会随安装自动迁移。

```powershell
& ./tools/prepare-windows.ps1
& ./apps/android/gradlew.bat -p apps/android -PoptimizedRust=true `
    :app-mobile:assembleDebug :app-mobile:assembleRelease :app-mobile:assembleDebugAndroidTest `
    :app-mobile:testDebugUnitTest :app-mobile:lintDebug
python -X utf8 tools/android-verify.py --app app-mobile
python -X utf8 tools/android-verify.py --app app-mobile --variant release
adb devices
$serial = "emulator-5586"
$apk = "target/android/build/app-mobile/outputs/apk"
adb -s $serial install --no-streaming -r "$apk/debug/app-mobile-debug.apk"
adb -s $serial install --no-streaming -r "$apk/androidTest/debug/app-mobile-debug-androidTest.apk"
adb -s $serial shell am instrument -w com.simple_live.app.debug.test/androidx.test.runner.AndroidJUnitRunner
$component = "com.simple_live.app.debug/org.simplelive.mobile.MainActivity"
adb -s $serial shell am start -S -W -n $component --es demo flv
```

替换为实际测试设备的序列号。最后一条命令启动离线 FLV。将 `flv` 改为 `hls` 可播放本地 HLS，移除 `--es demo flv` 进入正常首页。调试模式使用合成聊天和置顶留言，无需登录。只测单个 ABI 时给 Gradle 加 `-Pabis=x86_64`，给校验脚本加 `--abis x86_64`。

## 浏览与管理

界面参考 [Flutter 手机版 1.11.4](BASELINE.md)，在现有 Android 工程内用 Compose Material 3 实现。第一次打开时显示免责声明。窄屏使用底部导航，宽屏或横向窗口会在侧边放置导航栏。可在「我的 → 主页设置」调整导航和平台顺序。

- [首页与分类](../apps/android/app-mobile/src/main/java/org/simplelive/mobile/Home.kt)可左右滑动或点标签切站，下拉刷新，滚动到底部续载。点击卡片进房，长按可管理关注。再次点当前标签回到顶部，已经在顶部时刷新。进房返回保留浏览位置。
- 「首页 → 搜索」支持按房间、主播查找或用房间号进入。抖音仅支持房间搜索。可以把含直播间链接的文字分享到 Simple Live，也可从「我的 → 链接解析」粘贴。确认后跳转或选择画质、线路再复制直链。直链有时效，请勿公开转发。
- 「关注」支持开播状态刷新、筛选、分组管理和文件导入导出。标签可以拖动排序、长按改名。自动并发最多 4 个，手动可设 1 到 20 个。仅在关注列表可见时周期刷新。「我的 → 观看记录」可以搜索、删除或确认清空历史。「我的 → 关注设置」可调整刷新间隔和并发数。
- 「我的」提供主题、动态取色、播放与弹幕设置、定时关闭和开源许可。「其他设置」提供偏好导入导出和重置。导入时可分别勾选外观与主页、关注、弹幕、直播与聊天、定时和普通屏蔽词。播放日志默认关闭，启用后只在应用私有目录保留两份各不超过 64 KiB 的运行记录，可查看、导出和清空。调试包还提供本地 FLV 和 HLS 播放测试。
- [窗口布局](../apps/android/app-mobile/src/main/java/org/simplelive/mobile/AdaptiveLayout.kt)根据分屏后的可用空间调整列数。宽屏设置可同时显示菜单和选项。宽度至少为 960 dp、高度至少为 400 dp 时，可并排显示目录和搜索、历史或分类详情。系统报告分隔铰链或遮挡区时，两侧独立排版，支持左右展开和上下半折。

## 观看直播

- 竖屏上方为视频，下方为聊天。紧凑横屏自动全屏，宽横屏可并排显示视频和聊天。遇到分隔铰链时按位置分配视频和聊天区域。切换全屏、进入画中画和分屏调整宽度时保留播放器。画中画隐藏聊天，默认也隐藏屏幕弹幕。
- 单击画面呼出控制，默认双击切换全屏。在「我的 → 直播设置」开启「双击暂停或继续」可更改手势。左侧上下滑动调整当前窗口亮度，右侧控制媒体音量。锁定后只保留解锁操作，返回键依次解锁、退出手动全屏或离开房间。
- 「更多」可切换画质、线路和画面比例，截图、分享、从关注列表切台或调整弹幕。房内关注列表只显示已开播的主播。切台保留全屏状态和定时截止时间，最后 10 秒可选择延长 10 分钟。哔哩哔哩和斗鱼提供有效开播时间时，关注页与房间会显示开播时长。
- Android 10 及以上优先将截图写入相册的 Pictures/Simple Live 目录。旧系统和相册不可用时，可用系统文件选择器保存。
- 可在「我的 → 直播设置」分别指定默认清晰度与数据网络清晰度，配置 FLV 播放后端和缓冲。普通聊天与付费留言可独立关闭。屏幕弹幕和聊天共用屏蔽词及正则。列表至多保留 180 条普通消息与 20 条未过期付费留言，按站点消息标识去重。上滑查看历史时暂停自动跟随。
- 同一房间内换画质、切线路和短暂缓冲时保留当前聊天订阅。选画质还未返回就手选线路时，取消该画质请求。已过期的选择窗口不能修改新票据。自动回退后按当前线路的实际封装提示选择播放后端。前台观看时，如果当前画质不兼容且所有备线都已尝试，可[自动降低一档](android-player.md#自动降低画质)，画质菜单会显示「自动降档」。与 TV 共用[房间请求管理](../apps/android/shared/src/main/java/org/simplelive/android/RoomLoad.kt)，挂起时取消在途请求，保留用户选档及过期刷新状态。重开时按画质 ID 查找，拒绝或限流后不再自动刷新。
- 「我的 → 弹幕设置 → 弹幕刷新率」与 TV 共用档位，默认「自动 · 跟随屏幕刷新率」。保留已有手动值，可选 20、30、60 FPS 以及当前分辨率支持的高刷档位。折叠或换屏后保留手动选择，实际生效值受系统限制。房间内也可在「更多 → 弹幕设置」调整，点「保存」生效。播放诊断中的弹幕调度上限与视频帧率分别显示。
- 「我的 → 弹幕设置」可直接调节显示范围、透明度、字号、字重、速度和边距等。手动添加关键词时可用一对斜线包住正则表达式，正则只在本机使用。「更多 → 弹幕设置 → 弹幕自适应节能」默认开启，房内调整后点「保存」生效。低电量、省电模式或发热时可临时减少描边和可见条数，进一步降低弹幕刷新率。关闭开关即恢复所选样式。开关不修改已保存的刷新率、视频画质、线路或聊天连接。
- [自适应监听](../apps/android/shared/src/main/java/org/simplelive/android/AdaptiveOverlay.kt)只在前台可见、真实直播正在播放且屏幕弹幕已开启时工作。暂停、缓冲、隐藏弹幕、进入画中画、开启后台听直播、隐藏或替换视频区域、离房时停止监听。恢复观看后按当前状态重新判断。本地演示与压力测试不启用自适应。
- 普通后台会停止读流、解码和弹幕。主动打开「后台听直播」或关闭「进入后台自动暂停」后，会启用前台服务和系统媒体控制。退到后台时关闭视频轨，回前台等待新画面就绪。混合直播流可能继续下载视频字节。用户主动暂停后不会在返回时自动播放。停止、移除任务或定时到期会关闭当前会话。

## 账号与同步

- 「我的 → 账号管理 → 哔哩哔哩」可选网页登录、扫码登录或 Cookie 登录。[网页登录](../apps/android/app-mobile/src/main/java/org/simplelive/mobile/BiliWebLogin.kt)使用应用内的哔哩哔哩官方页面。按照 [Android 的 WebView 地址校验建议](https://developer.android.com/privacy-and-security/risks/unsafe-uri-loading)，登录窗口的主页面只接受指定哔哩哔哩域名的 HTTPS 地址。完成站点验证后会核验账号，页面未自动跳转时可以点「完成登录」。离开时清理本次网页会话。手动输入须使用本人账号的 Cookie，需包含 SESSDATA。三种方式均经站点校验才启用，默认只在本次会话有效。选择「加密保存」后可在本机手动恢复。退出账号保留保存项，「删除保存」会同时退出并删除本机记录。
- 「我的 → 账号管理 → 抖音」可输入单个 ttwid 值或带 ttwid= 前缀的字段。点「加密保存并使用」后，下次启动也会自动恢复。点删除图标并确认即可恢复默认访客。该配置仅用于抖音直播间和同源互动接口。访客能否获取某个清晰度取决于平台返回结果。
- 斗鱼和虎牙使用访客模式。账号与访客配置不参与列表同步、配置导入导出或日志记录。
- 「我的 → 数据同步」可手动创建、加入远程同步房间，或扫码识别房间号和局域网设备。扫码时才申请相机权限。远程房间使用旧客户端的服务，最多连接 10 分钟，退到后台或退出页面即断开。仅向可信设备确认发送关注、历史或普通屏蔽词。接收端先预览再确认合并。
- 「局域网同步 → 接收与发现设备」需主动开启。「本机文件」可导入 JSON、导出或恢复 ZIP 以及撤销最近的列表更改。「WebDAV → 连接并预览」的连接信息仅供本次操作，上传前先预览并校验远端版本。详见[迁移与同步](android-sync.md)。

## 既有开发版验证记录

新版的四站实播、账号、关注与同步、窗口适配结果见[移动端统一回归](android-mobile-qa.md)。以下为改版前的记录。

开发主机为 Windows x64。使用 Android 15 API 35 x86_64 隔离模拟器，默认分辨率 1080 × 2340，440 dpi。测试使用[合成样本](../benchmarks/android/README.md)，不读取个人配置、凭据或用户文件。

| 验证项 | 观测 |
| --- | --- |
| 旋转与画中画 | HLS 横竖屏切换保留同一个视频 View。FLV 进入系统画中画并展开，房间、会话与尝试编号保持不变 |
| 后台与系统媒体键 | Home 挂起，返回恢复。手动暂停在返回时保留。主动开启听直播后，后台和恢复前台保持同一次尝试，系统播放、暂停和停止有效 |
| 定时与聊天偏好 | 取消定时后继续播放，重新定时到期后房间及媒体通知关闭。关闭弹幕时聊天和置顶留言仍可到达，关闭二者后清空列表并停绘，视频保持同一次尝试 |
| 分屏与尺寸 | 在同一 AVD 模拟 1280 × 800、160 dpi 横屏，用系统任务栏拖入时钟进入多窗口。等分后视频与聊天变为上下布局，拉宽至约 838 dp 后恢复左右布局。调整分隔条前后均为会话 1、尝试 2。尝试 2 来自此前将系统设置切至前台后返回 |
| 界面与输入 | 访客按站点各抽测一个公开推荐房间。虎牙、斗鱼、哔哩哔哩和抖音均进入播放状态，出现画中画、画质、线路和聊天控件。未逐档切换，未对实网聊天内容取样。本地 FLV 演示另验证了窗口亮度手势、弹幕设置、合成聊天和置顶留言 |
| 待补验证 | ARM 手机与平板、厂商后台限制、真实来电和耳机拔出、长期功耗与温度、四站线路组合、付费留言实网时效、真实登录和 WebDAV 服务、旧版覆盖迁移 |

手机模块的 5 项 JVM 测试通过。设备检查包括 6 项[整机测试](../apps/android/app-mobile/src/androidTest/java/org/simplelive/mobile/MobileFlowTest.kt)和 2 项弹幕自适应测试。整机测试需要前台可交互的隔离模拟器，会操作 Home、旋转和系统媒体键。系统缺少画中画时跳过对应测试。模拟器的分辨率调整只能证明布局路径可用，真机平板结论另记。

新增[自适应生命周期测试](../apps/android/app-mobile/src/test/java/org/simplelive/mobile/AdaptiveOverlayTest.kt)检查重复通知、暂停、画中画、后台、听直播、开关与旧视图解绑。[设备测试](../apps/android/app-mobile/src/androidTest/java/org/simplelive/mobile/AdaptiveOverlayDeviceTest.kt)使用独立偏好文件和合成通知，检查旧设置的默认值、保存与恢复，以及 60 FPS 偏好在节能档暂降至 20 FPS 后恢复。横竖屏测试还检查本地演示不会启动节能监听。这些测试不改变系统电量或温度，也不用于计算节电百分比。

### 平板转译与分屏

2026-12-20 在 Android 13 API 33 Pixel Tablet 隔离模拟器上，使用 `--abi arm64-v8a` 安装四架构 Debug 包。核对 `primaryCpuAbi`、`libndk_translation.so` 和已安装 APK 的 SHA-256 后执行 8 项设备检查，全部通过。屏幕 2560 × 1600，320 dpi。额外使用本地 FLV 和系统「应用信息」对该调试包做分屏测试，不需要登录或联网。

| 窗口状态 | 可用宽高 dp | 视频容器宽高 px | 会话与尝试 | 累计提交帧 |
| --- | --- | --- | --- | ---: |
| 全宽 | 1280 × 800 | 1612 × 1210 | 1、1 | 22 |
| 等分 | 635 × 800 | 1270 × 714 | 1、1 | 65 |
| 拖动分隔条后 | 838 × 800 | 1055 × 1210 | 1、1 | 141 |

三次检查中，`VideoPlane`、`SurfaceView` 实例相同，Activity 持续处于 resumed 状态。画面首帧回调均显示 626 毫秒。应用从双栏切至上下布局，再回到双栏，期间播放持续前进。该结果仅覆盖此模拟器的同一段本地样本，未测真实网络重连、实体 ARM64 的硬件解码或功耗。

复测时在专用模拟器中打开该调试包的应用信息，记下系统设置的任务编号。启动本地样本后从系统最近任务分屏，或在提供下列 WMShell 命令的 API 33 镜像中用指定编号分屏。第一次在全宽下采样，然后在等分、拖动分隔条后重复最后一条命令，结合播放器诊断观察会话与尝试。应在短样本自然重播前检查完毕。

```powershell
$s = 'emulator-5588'
$pkg = 'com.simple_live.app.debug'
adb -s $s shell am start -W -a android.settings.APPLICATION_DETAILS_SETTINGS -d "package:$pkg"
$record = (adb -s $s shell dumpsys activity activities | Select-String 'topResumedActivity.*com.android.settings' | Select-Object -First 1).Line
if ($record -notmatch ' t(\d+)\}') { throw '未取得调试包的应用信息任务' }
$settingsTask = $Matches[1]
adb -s $s shell am start -S -W -n "$pkg/org.simplelive.mobile.MainActivity" --es demo flv
adb -s $s shell dumpsys activity $pkg | Select-String 'mCurrentConfig=|mResumed=|VideoPlane\{|SurfaceView\{'
adb -s $s shell dumpsys activity service SystemUIService WMShell splitscreen moveToSideStage $settingsTask 1
adb -s $s shell dumpsys activity $pkg | Select-String 'mCurrentConfig=|mResumed=|VideoPlane\{|SurfaceView\{'
```

结束后用系统手势退出分屏，或执行 `adb -s $s shell dumpsys activity service SystemUIService WMShell splitscreen removeFromSideStage $settingsTask`。
