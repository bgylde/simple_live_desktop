# Simple Live · Android TV 开发版

Android TV 是当前优先验证的平台。原桌面客户端仍是根工作区默认目标。TV 入口位于 [MainActivity](../apps/android/app-tv/src/main/java/org/simplelive/tv/MainActivity.kt)，使用 Kotlin、系统 View、RecyclerView 和 DiffUtil。支持遥控器，最低 Android 6.0（API 23）。[应用清单](../apps/android/app-tv/src/main/AndroidManifest.xml)在同一个主界面注册了普通桌面和 Leanback 两种入口，兼容只显示普通桌面应用的电视盒子。

## 本地构建

在仓库根目录运行。准备仓库固定的 Rust 工具链、Python 3.11 或更新版、JDK、Android SDK、平台工具、Android 36、Build Tools 36.0.0 和 NDK 28.2.13676358。设置 `ANDROID_HOME` 和 `JAVA_HOME`。本机用 Android Studio 的 JBR 25 和仓库中 Gradle 9.6.0 Wrapper 验证。首次构建要下载依赖。Debug 另需 PATH 中的 FFmpeg 命令支持 lavfi、libx264、AAC 和 HLS。

```powershell
& ./tools/prepare-windows.ps1
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
& ./apps/android/gradlew.bat -p apps/android -PoptimizedRust=true :app-tv:assembleDebug
```

输出在 `target/android/build/app-tv/outputs/apk/debug/app-tv-debug.apk`。正式包使用 `com.simple_live.tv`，调试包使用 `com.simple_live.tv.debug`。两者均与旧 TV 独立安装，旧版私有数据不会随安装自动迁移。默认包含 arm64-v8a、armeabi-v7a、x86、x86_64。只测单一设备时可传 `-Pabis=x86` 等实际 ABI，省略 `-PoptimizedRust=true` 可调试 Rust。可用 `-Ppython=路径` 指定 Python。Linux 或 macOS 以 `sh apps/android/gradlew -p apps/android` 调用相同任务，并跳过 Windows 环境脚本。

`assembleRelease` 使用 `com.simple_live.tv`，支持[本地正式签名](android-notices.md#本地正式签名)，版本号和版本码由[两端共用的 Gradle 配置](../apps/android/gradle.properties)指定。[同调试签名覆盖测试](android-tv-upgrade.md)在独立模拟器执行。正式升级仍须核实旧包分发版本、签名和真实设备迁移。保留原包及数据，卸载或清除数据会丢失私有目录。

### 模拟器

用设备管理器创建 Android TV AVD，启动后先用 `adb devices` 核对序列号。以下示例针对单台 API 34 x86 模拟器，仪器测试会安装和卸载测试包，使用隔离的模拟器数据。

```powershell
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 testDebugUnitTest lintDebug `
    :app-tv:connectedDebugAndroidTest :core-bridge:connectedDebugAndroidTest `
    :core-player:connectedDebugAndroidTest :core-danmaku:connectedDebugAndroidTest
$serial = "emulator-5582"
$component = "com.simple_live.tv.debug/org.simplelive.tv.MainActivity"
adb -s $serial install -r target/android/build/app-tv/outputs/apk/debug/app-tv-debug.apk
adb -s $serial shell am start -W -n $component
adb -s $serial shell input keyevent 20 20 23
```

离线验收时可从设置选择 FLV、HLS 或独立弹幕回放。也可在上面的启动命令中使用 `am start -S -W -n $component --es demo flv`，将最后一项换成 `hls` 或 `danmaku`。用 `--es demo channels` 可打开两批合成频道，通过实际目录测试滚动到底部自动加载、刷新重排、焦点恢复和长按切台。相邻频道交替播放 FLV 和 HLS。封面标记为“演示”，编号在重排前后保持不变。调试样本是工具生成的测试图和正弦波，详见[输入校验和基准](../benchmarks/android/README.md)。在本地视频的控制栏可进行[断流和 Surface 重建测试](android-tv-faults.md)。Release 不附带这些样本。

## 遥控器

顶部栏目从左到右依次为「关注」「推荐」「分类」「历史」，启动时默认进入「推荐」。时钟右侧依次是搜索和设置图标。平台顺序与桌面端一致，依次为哔哩哔哩、斗鱼、虎牙、抖音。首次使用选中哔哩哔哩，此后保留上次选择。

在「分类」页，左侧上下切换分组，右侧直接显示分区。按右键或确认键移到分区，选中后按确认查看直播列表。按返回键回到原分区。只有一个分组时直接显示分区。

选择设置图标或按菜单键进入设置页。焦点移到左侧项目时，右侧自动显示相应内容。选中「播放与弹幕」按右键或确认键即可编辑。账号、同步、备份等操作需按确认键才会启动各自的流程。

| 操作 | 首页和目录 | 直播间 |
| --- | --- | --- |
| 方向键 | 在栏目、图标、工具栏和卡片间移动。滚动到底部自动加载更多 | 上下切台，左键打开频道，右键打开设置。控制栏内移动焦点 |
| 确认 | 进入栏目、选择平台和分区，或打开当前卡片 | 打开控制栏，调整画质、线路、关注、弹幕、定时、诊断 |
| 长按确认 | 管理关注，在历史中可删除记录 | 开关弹幕，松开不触发单击。正常接收按下时，即使遥控器不发重复事件也按系统长按时限识别。若按下事件已[积压一个长按周期](android-tv-faults.md#按下与松开都延迟送达)，等系统长按标志或松键时判定 |
| PAGE_UP／PAGE_DOWN | 快速移到上一批或下一批的首张卡片 | — |
| 菜单 | 打开设置页。在设置内按菜单键或返回键逐级退回原位置 | 打开快捷设置或收起控制栏 |
| 返回 | 从分区直播列表回到分区。其他列表先回到顶部栏目，再回「推荐」，在「推荐」栏目上返回退出 | 先关闭浮层，再回到进入前的卡片。设置中可选双击退出 |
| 播放／暂停、停止 | — | 播放、暂停和切换键在控制栏打开时也有效，焦点留在当前按钮。持续按住只执行一次。停止键退出播放并取消重试和定时器 |

直播列表连续显示，工具栏不显示页码和翻页按钮。新卡片按平台和房间号去重后追加。加载更多失败时，已有卡片仍可浏览，在底部按向下键重试。「关注」和「历史」的站点筛选对已有卡片和后续追加的卡片都生效。搜索框支持输入房间号直接进房，取消编辑会保留已提交的关键词。详见[目录与搜索复测](android-tv-directory.md)。

长按上下键只更新待播频道，松键后等 270 ms 合并连按。若按住期间打开快捷设置或控制栏，先确定最后选中的频道，避免松键被浮层接收后停在黑屏。进入控制栏后可用上下键移动焦点。首次选台时固定候选顺序和下标，后续重复按键不再遍历全部关注。期间更新的开播状态在下一轮选台生效。

上下键优先在正在直播的关注中切换，刚进房时也可使用当前列表的直播卡片。资料库每次读取最多 48 条关注或历史。观看页先查进房时所在的一批关注，再向后查到末尾并绕回开头，最终按资料库顺序展示。从其他入口进入时从头开始。已知开播的卡片可立即切换，其余每批至多 4 项，遇限流或连续一整批网络故障时停止。切台暂停检查，完成选台后恢复未完成批次。进入后台取消扫描并关闭频道选择窗口。唤醒后重新核验关注的开播状态，不再使用休眠前的目录。如果暂无已确认开播的关注，可稍后再试或返回目录刷新。离线演示继续使用合成目录。[跨页测试](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvFavoriteChannelsTest.kt)用 99 条关注核对第 2 页进房、跨页选台、跳过未开播频道和旧查询失效。另有一组模拟休眠期间停播、预览受限和后续查询限流，验证已确认的频道仍可切换。

控制栏的关注按钮会先显示「关注查询中」，再根据实际状态显示「关注」或「取消关注」。查询和保存期间保留焦点，按确认不会重复提交。失败时可选择「重查关注」。[预览房间回归](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvFollowStateTest.kt)还检查了切台后旧房间的读写结果不会覆盖当前按钮。进房受限或仅能预览时，休眠再唤醒仍可按确认选择「重试」，不会自动再次请求该房间。

默认使用站点提供的首选画质。若盒子解码吃力，可在「设置 → 播放与弹幕」开启「按站点记住手选画质」，再通过控制栏选择流畅的档位。应用只在播放成功后保存档位编号，下次进房有相同档位才使用。关闭开关会清除已记住的编号，播放失败时「重试」会尝试站点默认档位。切换画质期间退到后台，回前台后会继续用户的选择并保留暂停状态。若播放地址同时过期，先等选档结果。站点拒绝或限流时停止自动请求，允许手动重试。需要重新取流时按画质 ID 恢复，过期自动刷新只执行一轮，休眠不会重置次数。

在「设置 → 播放与弹幕」中可以关闭默认启用的[弹幕自适应节能](android-power.md)。观看直播时，系统省电、低电量或发热会暂时降低弹幕绘制负载。控制栏打开时直接更新提示并保持焦点。节能档会提示可手动调低画质。自动调整不切换视频线路或清晰度，不写回用户设置。离开直播间或暂停会解绑系统监听。调试用本地样本保持固定档位。

### 播放器选择

「播放与弹幕 → 播放器」默认选中 MediaCodec。播放 AVC/AAC FLV 时复用 Media3 的 FLV 解封装，直接使用系统解码器输出。遇到不兼容的输入可回退到 Media3。调试版和发布版都可选择「Rust FLV + MediaCodec · AVC/HEVC」。升级后保留已手选的播放器。MediaCodec 和 Rust FLV 均可配置低延迟、均衡或稳定三档 FLV 缓冲，HLS 仍交给 Media3。播放时打开「诊断」可看本次实际后端、解码器、视频尺寸、位深、音轨、关键帧及丢帧数据。指标定义见[播放诊断](android-playback-metrics.md)。

Rust FLV 现可接收两种 [HEVC-FLV 封装](android-hevc.md)。Android 10 以上可单独允许受限制的软件解码回退，默认关闭。专项样本有单独的授权开关。普通通用包不带这两份额外测试媒体。

### 弹幕刷新率

在「设置 → 播放与弹幕 → 弹幕刷新率」选择「自动」即可跟随当前屏幕。新安装默认使用自动档，已手选的帧率继续生效。固定档保留 20、30 和 60 FPS，并根据当前分辨率下的显示能力提供 90、120、144 FPS 等更高档位。换屏后原选择仍会保留，绘制上限随当前屏幕调整。

滚动弹幕会向系统请求较高刷新率，实际显示取决于电视、盒子、输出模式和系统调度。此设置不改变直播视频帧率和弹幕速度。开启自适应节能后，节能档仍会临时限至 20 FPS。详见[绘制时序](android-danmaku.md)。

## 组件与数据边界

- [core-bridge](../apps/android/core-bridge) 在构建时通过 [android-native.py](../tools/android-native.py) 生成 UniFFI Kotlin 绑定及各 ABI 共享库。站点、账号会话、聊天、播放票据和 SQLite 数据由 [simple_live_ffi](../crates/simple_live_ffi) 持有。工作线程处理网络和文件。直播地址不进入 View 或历史记录。
- [播放器](android-player.md) 的默认 FLV 路径使用 MediaCodec、Surface 和 AudioTrack 输出 AVC/AAC。真实直播使用 Rust 网络层。播放控制、故障恢复、代次和关闭由同一个会话管理。后台与休眠时停止媒体、聊天与绘制，回前台尊重手动暂停。
- [弹幕](android-danmaku.md) 使用 Rust 过滤与排版、Android 字体测量与 Canvas。普通屏蔽词在数据库中，正则、字号、速度、区域、不透明度等设备偏好单独保存。手工删除最后一个普通词后可以撤销。空文件导入仍不能清空已有词表。斗鱼在 Android 使用系统信任链的 OkHttp WebSocket 承载 Rust 协议。
- 账号界面仅提供哔哩哔哩扫码，其余三站访客使用。默认仅保留内存会话。主动保存后，Android Keystore 管理密钥，加密文件位于 noBackupFilesDir，恢复需手动选择。登录窗口禁止截屏。
- [同步与导入](android-sync.md)支持局域网传送、单列表 JSON 和备份 ZIP。接收须手动开启，离开窗口或进入后台即关闭。旧协议为明文传输，仅在可信网络使用。写入前可查看新增、冲突及实际合并更新数，核对重复、损坏或不支持的记录。超过 5 条待确认记录可按来源序号翻页。确认覆盖需再次核对移除数。没有实际变化时保留最近一次导入的撤销机会。另有[旧版 TV 列表迁移](android-legacy-bridge.md)、[手机偏好导入](android-tv-config.md)和 [WebDAV 备份](android-webdav.md)。
- [依赖声明](../THIRD_PARTY_NOTICES.md) 和逐项许可随包放在 `assets/licenses/`。分发前还需[核对最终原生依赖与对应源码](android-notices.md)、签名和升级路径。查看[迁移基线](BASELINE.md)和[桌面更新兼容性](repository-migration.md)。

## 已验证范围

[小米盒子 4 SE 实测](android-tv-box.md)记录了 Android 7.0 ARM32 真机的启动、遥控器、连续换台和四站访客直播结果。下文的历史记录保留原测试环境与限制。

Windows、Android TV API 34 x86、1920 × 1080、320 dpi。在开发过程中使用公开房间访客实测，当时使用 Media3 的诊断记录如下。耗时从启动当次播放尝试起算，未计入推荐列表加载和进房解析。每项是单次样本，受网络和并行编译影响。

| 站点 | 可见首帧回调 | 观察结果 |
| --- | ---: | --- |
| 虎牙 | 1053 ms | 有弹幕。连续按两次下键只启动一次新尝试，后续两次切台为 753 和 614 ms。长按确认后停绘，返回恢复原卡片 |
| 斗鱼 | 473 ms | 修复传输后第二个房间收到并绘制弹幕。前一间有画面，观察期未收到消息 |
| 哔哩哔哩 | 516 ms | 访客播放和弹幕可用 |
| 抖音 | 542 ms | 第二个房间有画面与弹幕，切画质 786 ms、暂停恢复 766 ms、模拟器休眠唤醒 684 ms。首个房间出现格式错误，后续公开推荐未能复现 |

本地 F06 在同一模拟器交替运行 50 次 FLV 与 50 次 HLS。100 次会话均通过画面、音频输出和释放断言，累计释放 200 个解码器和 50 个 FLV 读取句柄。运行命令见[播放器验证](android-player.md)。这项测试使用合成输入，真实网络百次切台另测。

### 同房切换与取消

切换画质时保留原画面，拿到新票据后再切换。若这时又手选了线路，观看页取消待处理的画质请求，关闭迟到的票据，继续使用原票据播放所选线路。如果选择窗口还在显示时票据已更新，确认旧选项只提示重新选择。切换播放器会根据设备解码能力、线路封装及近期故障[重新选线](android-player.md#tv-自动选线和手选画质恢复)。手动指定的线路优先，菜单编号保持不变。

若新画质在出画前遇到网络或解码等故障，观看页会在剩余次数内尝试恢复同房上次出画的档位和线路。恢复只试一次，沿用原弹幕会话。

未触发恢复且当前档位的兼容线路都不支持时，如能确定下一档且有剩余尝试次数，播放器会[自动降低画质](android-player.md#自动降低画质)。打开控制栏即可看到「自动降档」。这次选择不写入按站点保存的手选偏好。

抖音进房时若已同时返回其他档位的可用线路，可以在同一次进房后的 60 秒内按画质选择。换档不会延长时限。任一地址过期、时钟异常或读取时收到拒绝、限流等失效信号，都会丢弃整批备用线路。未命中时走原有的站点解析。地址只保留在内存中。

同一房间切换画质、线路或等待自动恢复时，正在接收的弹幕继续使用原连接。暂停会取消接收，恢复时由最新票据重新创建。如果站点已拒绝本次弹幕订阅，换画质不会再次发起请求。

[TvRoomSwitchTest](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvRoomSwitchTest.kt) 使用合成 FLV 与可控制返回时机的票据，检查快速连选、旧窗口、弹幕接收次数与暂停恢复。选档和旧票据同时失败时，分别模拟超时与站点限流，检查是否允许重新解析。另在选档和过期刷新中途模拟休眠，让旧请求迟到，并改变新票据的画质顺序。断言按 ID 恢复选择、关闭迟到票据，再次过期时由用户决定是否重试。可在安装调试包及对应测试包后单独复测。

```powershell
adb -s emulator-5582 shell am instrument -w -e class org.simplelive.tv.TvRoomSwitchTest com.simple_live.tv.debug.test/androidx.test.runner.AndroidJUnitRunner
```

### 访客画质与线路抽测

要单独复测分类直播，可加 `--category-index 5`，按站点原始分类列表从 1 起算，允许 1 至 32。分类和推荐页都可以用 `--room-index` 选择该页正在直播的第几个公开房间。指定分类后只读取该分类的首页，找不到时停止。分类序号和顺序可能随站点更新而变化。

[TvGuestPlaybackTest](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvGuestPlaybackTest.kt) 默认跳过，调用时显式指定一个站点。仅在隔离调试设备上运行。默认选择推荐首页第一个正在直播的公开房间。`--room-index 2` 可改选第二个，序号范围为 1 至 32。每次只选一个，不循环尝试其他房间。指定序号时，测试包必须回显相同序号。没有备选画质或线路会单独记录。遇到站点限制、登录要求、验证或加载错误时停止该轮。公开房间内容、推荐顺序和可用线路随时间变化，不适合用于性能对照。

```powershell
& ./tools/prepare-windows.ps1
& ./apps/android/gradlew.bat -p apps/android -PoptimizedRust=true :app-tv:assembleDebug :app-tv:assembleDebugAndroidTest
$s = 'emulator-5582'
$dir = 'target/android/build/app-tv/outputs/apk'
adb -s $s install --no-streaming -r "$dir/debug/app-tv-debug.apk"
adb -s $s install --no-streaming -r "$dir/androidTest/debug/app-tv-debug-androidTest.apk"
python -B -X utf8 benchmarks/android/guest.py --serial $s --site huya --check-build
```

站点参数可选 `huya`、`douyu`、`bilibili`、`douyin`。[主机脚本](../benchmarks/android/guest.py)通过包管理器读取 APK 路径，使用 `--check-build` 时先核对应用和测试包的 SHA-256。测试在本地目录上打开真实观看页，使用独立偏好和内存数据库，不写入用户历史。只使用访客态，哔哩哔哩有活动登录会话时拒绝执行。

默认核对 `target/android/build`。使用独立构建目录时，可传入 `--check-build <目录>`，目录下需要有 `app-tv/outputs/apk`。`--mute` 只将本轮播放器音量设为零，保留音频解码和播放时钟，不改系统音量和应用偏好。报告里的 `mute_requested` 记录测试请求，静音测试无法判断扬声器效果。

按确认键打开控制栏，默认用方向键选择相邻画质，再在新画质下选择相邻线路。选画质要等新票据生效并核对档位编号，选线路要核对原票据和新线路序号。每次要求房间与会话一致、尝试编号增加、收到首帧回调并持续提交新帧。如果操作时旧线路自动重试或选中线路被回退，本轮不能据此确认切换成功。

访客脚本不传后端时固定用 Media3 作对照。要测 TV 默认的 FLV 路径，请传 `--backend MEDIA_CODEC`。加 `--backend RUST_FLV` 可在同一观看页验证 Rust 解封装与 MediaCodec 输出。也可显式指定 `MEDIA3`。显式选择时，测试包须先回显请求，且每个出画阶段都要报告实际后端、首帧渲染时间戳和回调时间。系统未提供有效时间戳时渲染时间记为空。若选中的线路直接走 Media3，或播放异常后回退到 Media3，报告会保留实际出画结果并将该阶段标记为 `backend_mismatch`，随即停止。指定画质或手选线路后发生自动换线时，也会保留实际线路与计时。若仍是所选后端，标为 `source_fallback`，不会计入手选成功。试播失败后恢复到原画质时保留实际出画数据，后端一致时标为 `quality_restored`，不计为切档成功。该检查不改变用户设置，不会为通过测试而强制播放不兼容格式。

画质和线路可以指定一项或两项。序号按页面顺序从 1 开始，最多 32。每次移动只发一个方向键，等待焦点落到相邻位置后再继续，按确认才执行切换。线路按切换画质后的列表选择。指定当前选项、超出实际数量或遇到旧测试包未回显目标时都不能通过。每条命令只取一个公开房间，请根据站点返回的选项单独执行。

```powershell
python -B -X utf8 benchmarks/android/guest.py --serial emulator-5582 --site huya --backend RUST_FLV --check-build
python -B -X utf8 benchmarks/android/guest.py --serial emulator-5582 --site bilibili --source-index 3 --check-build
python -B -X utf8 benchmarks/android/guest.py --serial emulator-5582 --site huya --quality-index 3 --source-index 3 --check-build
```

输出在 `target/android/guest/`。只保留站点、测试时间、包摘要、API、应用 ABI、阶段、推荐序号、画质和线路序号、候选线路数和排序最靠前的至多四个线路序号、解码器及格式等诊断字段，不保存房间标识、主播信息、弹幕、直链、原始响应或仪器日志。`test_ok` 表示本次可执行的步骤完成，`all_switches_verified` 要求两种切换都实际成功。帧提交证明播放器在工作，不能代表物理屏幕逐帧呈现。

每个阶段会记录首次和最近一次失败所在的尝试、原线路、后端、处理步骤及原因枚举，并给出自动重试与换线次数。输入错误只允许预定义的重定向类别、HTTP 状态码和少量固定分类。Rust 解封装的[固定错误码](android-flv.md#固定错误码)只允许出现在对应的后端、阶段和错误分类下。电视控制栏和手机线路菜单提示“自动换线”。手选后清空前一次操作的失败记录。播放已经停止时，打开诊断面板只读取现有状态。订阅“保持”表示切换前后观看页使用同一个弹幕会话，无法据此推断服务端是否持续推送。“未观察”表示至少一侧没有可核对的会话。切换导致会话重建时本轮失败。

#### 单房间抽测记录

2026-12-20，API 34 x86 TV 模拟器，首轮使用更新切换逻辑前的四架构调试包，通过 `--check-build` 核对包摘要。各站均由 Media3 与 `c2.goldfish.h264.decoder` 解码 AVC。每次独立启动，画质和线路序号从 1 开始。以下时间是本次播放尝试的首帧回调，未包括推荐页与站点解析等待时间。

| 站点 | 起播 | 相邻画质 | 相邻线路 |
| --- | --- | --- | --- |
| 虎牙 | FLV，2560 × 1440，1,041 毫秒 | 第 1 档切至第 2 档，共 6 档。1920 × 1080，657 毫秒 | 第 1 条切至第 2 条，共 3 条。668 毫秒，同一会话依次为尝试 1、2、3 |
| 斗鱼 | FLV，1920 × 1080，850 毫秒 | 第 1 档切至第 2 档，共 3 档。1280 × 720，432 毫秒 | 当前画质仅返回一条，未验证切换 |
| 哔哩哔哩 | 两次均为 FLV，540 × 960，1,078 和 1,112 毫秒 | 访客仅一档，未验证切换 | 首次未通过，未记录具体失败类型。复测从 4 条中的第 1 条切至第 2 条，829 毫秒 |
| 抖音 | 两次均经尝试 2 在第 2 条线路起播，1080 × 1920，4,745 和 2,681 毫秒。复测确认 MPEG-TS | 首次从 5 档中的第 1 档切到第 2 档，尝试 4 出画，3,346 毫秒，尺寸未变。复测未确认取得所选档位的新票据 | 首次未通过，复测在选画质时停止。未验证切回第 1 条线路 |

第一次抽测没有记录失败分类，且未识别 Rust 返回的 `mpegts` 名称。更新仪器和主机解析后，仅复测哔哩哔哩与抖音。当时抖音选择画质需要重新请求房间并按档位编号查找来源，已有结果不足以区分站点响应变化与请求失败。未复用直链，未尝试登录或绕过限制。复测不保证推荐列表返回相同房间。这些数据仅用于互通检查，不能据此比较站点性能或认定全站线路可用。

#### 更新同房切换后的复测

2026-12-20，API 34 x86，使用补充首次失败分类前的普通调试包和对应测试包。每站取推荐页一个公开房间，均为 Media3、FLV、AVC、`c2.goldfish.h264.decoder`。下表为播放尝试的首帧回调时间，单位为毫秒。所有实际进行的切换都保持了原有弹幕会话。

| 站点 | 起播 | 遥控选择画质 | 遥控选择线路 |
| --- | --- | --- | --- |
| 抖音 | 1920 × 1080，760 | 第 1 档切到第 2 档，共 4 档，545。新票据与档位生效，分辨率相同 | 从 4 条中的第 1 条切至第 2 条，503。会话内依次为尝试 1、2、3 |
| 虎牙 | 2560 × 1440，918 | 第 1 档切到第 2 档，共 6 档，1920 × 1080，788 | 从 3 条中的第 1 条切至第 2 条，531。会话内依次为尝试 1、2、3 |
| 斗鱼 | 1920 × 1080，786 | 第 1 档切到第 2 档，共 3 档，1280 × 720，490 | 只提供一条线路，未验证 |
| 哔哩哔哩 | 540 × 960，1,151 | 访客只有一档，未验证 | 选第 2 条，最终在第 3 条出画，未通过手动换线检查 |

哔哩哔哩样本有 4 条线路。选线后有 2 次自动重试，其中 1 次更换线路。最近一次失败发生在第 3 次尝试，打开第 3 条线路超时，随后第 4 次尝试恢复。这条诊断不能证明第 2 条线路的原始失败原因。

独立再抽一次哔哩哔哩，起播 1,429 毫秒。手选第 2 条时报告 `OPEN / UNSUPPORTED`，自动换到第 3 条后恢复，弹幕会话保持。这个分类包含无效输入和不支持的输入，也可能来自重定向校验，不能据此断定视频编码不支持。保留现有的地址、重定向及请求头检查，两次回退均未计为手选成功。

### 逐项选择与自动换线复测

2026-12-20，API 34 x86。以下为当时调试包的首帧回调时间，单位为毫秒。通过 `--check-build` 核对两份已安装 APK，使用 Media3，每行各取一个访客房间。时间从每次播放尝试开始计算，不含进入目录、解析和操作遥控器的时间。

| 站点 | 起播 | 画质 | 线路 |
| --- | --- | --- | --- |
| 虎牙 | 2560 × 1440，1,103 | 6 档选第 2 档，1920 × 1080，636 | 3 条选第 2 条，660 |
| 抖音 | 1920 × 1080，799 | 4 档选第 2 档，分辨率不变，415 | 4 条选第 2 条，560 |
| 斗鱼 | 1920 × 1080，872 | 3 档选第 2 档，1280 × 720，569 | 只有一条，未验证 |
| 哔哩哔哩 | 540 × 960，851 | 只有一档，未验证 | 4 条选第 2 条，跳转被拒，自动切至第 3 条，手选未通过 |
| 哔哩哔哩 | 540 × 960，1,330 | 只有一档，未验证 | 从第 1 条 FLV 手选第 3 条 MPEG-TS，920 |
| 哔哩哔哩 | 540 × 960，1,010 | 只有一档，未验证 | 从第 1 条 FLV 手选第 4 条 MPEG-TS，1,222 |
| 虎牙 | 2560 × 1440，982 | 指定第 3 档，1920 × 1080，1,160 | 指定第 3 条，1,207 |

所有实际执行的切换均保持同一弹幕会话。哔哩哔哩第 2 条的首次与最近失败都发生在尝试 2，记录为 `MEDIA3 / OPEN / UNSUPPORTED / redirect_domain`。目标域名不符合原有媒体重定向限制，未跟随该跳转。一次自动换线后在尝试 3 恢复。没有放宽来源或请求头限制。第 3、4 条分别为另外两次手选，均在尝试 2 出画，无自动重试。

Windows 上另用 `SIMPLE_LIVE_BILI_GUEST_PROBE=1` 启用 `cargo test --locked --release -p simple_live_sites public_guest_line_probe -- --ignored --nocapture`。一次访客抽样的两条 FLV 和两条 MPEG-TS 均能打开。站点、时刻、网络和推荐房间可能不同。宿主检查只能说明当时的读取情况，不能替代 Android 的出画与手动切换结果。

### 通用包访客复测

2026-12-20，API 34 x86 TV。校验通用包 `4b1c888cd256…` 与仪器包 `2b7eaee25743…` 后，每次从指定站点的推荐页取一个公开房间。下表时间均为对应播放尝试开始到首帧回调的毫秒数。所有成功出画的阶段都使用 Media3 和 AVC。所有实际完成的切换均保持弹幕订阅。

| 站点 | 起播 | 切画质 | 切线路 |
| --- | --- | --- | --- |
| 虎牙 | 2560 × 1440，999 | 第 2 档，1920 × 1080，842 | 第 2 条，666 |
| 斗鱼 | 1920 × 1080，967 | 第 2 档，1280 × 720，528 | 仅 1 条，未测 |
| 哔哩哔哩 | 540 × 960，1,476 | 访客仅 1 档，未测 | 第 2 条，851 |
| 抖音复测 | 1920 × 1080，795 | 第 2 档，换到第 2 条后 507 | 第 3 条，MPEG-TS，1,907 |

抖音第一次没有取得可核对的起播记录。报告只保留“应用检查异常”，未保存原始异常，因此不能还原起因。离线测试确认旧脚本不能识别附有播放状态的错误分类。新版脚本仅匹配固定格式，额外保留会话、尝试、阶段枚举与提交数，未知内容仍丢弃。没有改动 APK，独立复测时推荐房间可能变化。切画质时第 1 条线路因 `redirect_domain` 被拒绝，随后第 2 条成功，手动切换到第 3 条也成功。所有域名和请求头限制仍然生效。

### Rust FLV 访客抽测

2026-12-20，API 34 x86 TV。通用包 `bb4d77ebddd9…` 和仪器包 `d050e24c5ddd…` 均通过 `--check-build`。四站各抽一个公开推荐房间，指定 `--backend RUST_FLV`。下表时间为本次尝试开始至首帧渲染 / 回调的毫秒数，不含目录、解析和之前失败尝试的耗时。出画视频均为 AVC。

| 站点 | 起播 | 切画质 | 切线路 |
| --- | --- | --- | --- |
| 虎牙 | Rust 解封装失败，Media3 同线路出画，2560 × 1440，1,562 / 1,563 | 因后端变化停止 | 未执行 |
| 斗鱼 | Rust，1920 × 1080，1,197 / 1,400 | Rust，第 2 档，1280 × 720，1,111 / 1,230 | 仅 1 条 |
| 哔哩哔哩 | Rust，1280 × 720，1,218 / 1,366 | 仅 1 档 | 选第 2 条，实际由 Media3 在第 3 条 MPEG-TS 出画，1,322 / 1,325 |
| 抖音 | Rust，1920 × 1080，1,107 / 1,269 | 第 2 档第 1 条失败，Media3 改用第 2 条 FLV 出画，1920 × 1080，865 / 866 | 因后端变化停止 |

虎牙第一次尝试报告 `DEMUX/MALFORMED`，第二次改用 Media3。错误分类无法单独确定原始标签或损坏原因。哔哩哔哩与抖音均在尝试 2 和 3 遇到 `OPEN/UNSUPPORTED`、`redirect_domain`，尝试 4 在其他线路出画。没有放宽域名检查。三次实际发生的切换均保持原有弹幕会话。斗鱼完成了可选步骤，其余三站因实际后端与请求不同而停止。没有房间同时验证了 Rust 路径的手选画质和手选线路。

### 功能回归记录

| 验证项 | 结果 |
| --- | --- |
| 遥控器 | 在公开直播间添加关注，关闭控制栏并返回，焦点落回同一张卡片。强制停止应用并重启后，关注和历史各有一条记录。按关键词搜索返回 5 张卡片 |
| 模拟器内的局域网接收 | 主动开启接收，使用 adb 端口转发访问模拟器回环。发送一条合成屏蔽词，取消后再次预览仍是新增 1 项。合并后再发显示新增 0、跳过 1。撤销后再次显示新增 1。退出接收后端口停止响应。另有[两台电视的六次传输](android-lan-pair.md)验证四张表的预览与合并 |
| 升级和备份 | [同签名升级测试](android-tv-upgrade.md)以旧 TV 调试包与 Dart 合成数据验证并存、覆盖、合并及撤销。[手机弹幕偏好](android-tv-config.md)保留不匹配档位。[WebDAV](android-webdav.md)在两代模拟器验证焦点、预览、冲突和取消，使用合成传输 |
| 工程验证 | Windows 下工作区测试 873 通过、90 忽略。其中站点包 116 通过、19 忽略。格式检查和全特性 Clippy 通过。另启用两个受控媒体文件测试时，FLV 包通过 24 项 |
| Android | TV 和共享模块的 120 项 JVM 测试通过。四个模块的 Debug Lint 共 0 个错误、31 条警告。API 24 与 API 34 各通过 156 项常规仪器测试，另各跳过 26 项。按参数开启的专项测试单独统计 |
| 电视应用 | 90 项通过。覆盖封面取消、跨页关注、唤醒重查与手动重试、延迟删除与待机后的栏目定位、账号、同步、备份、帮助和关于页的焦点恢复。观看页覆盖预览关注状态、长按确认、[迟到短按](android-tv-faults.md#迟到的短按误切换弹幕)、切台浮层、媒体键、目录重排与分页、手选画质记忆、自动降档、首次与末次失败、自动换线提示及失败后只读诊断 |
| 电视应用的数据检查 | 已计入电视应用的 90 项。覆盖慢速 JSON 读取与取消、待确认序号分页、无变化时的撤销保护、分组覆盖与成员变更提示、长地址 WebDAV 上传确认与取消、确认后的本机写入、凭据加密与损坏处理、ZIP 与存储 |
| 共享模块 | 桥接 15 项、播放器 38 项和弹幕 13 项通过，包含播放器交接、暂停恢复和释放。API 34 此前出现过[首次出画异常](android-tv-faults.md#api-34-首次出画异常)和[旧输出退出超时](android-tv-faults.md#api-34-等待旧输出退出超时)，已保留失败和复测数据 |
| [媒体矩阵](android-media-matrix.md) | 两代模拟器合计覆盖 720p30 至 4K30 的 AVC。API 24 核验 HEVC 的两种 720p HLS 分片。API 24 和 34 均通过两种 [HEVC-FLV](android-hevc.md) 的播放与恢复。另有长 GOP、无音频、截断、时间戳跳变、流内参数变化和恢复。另完成一轮 [1080p60 连续采样](../benchmarks/android/README.md#1080p60-正式窗口)，每秒提交 59.84 帧，实际物理呈现帧率未测 |
| [本地切台与待机](android-tv-stress.md) | 三种后端各在同一观看页切台 100 次，分别归还 101 份票据和 202 个解码器。另在 API 24 跑 25 轮进出，共 100 次媒体会话。75 次核对了视频 Surface 的动态画面，25 次在准备时切离。API 24 和 API 34 另各通过 2 轮系统待机，播放时唤醒恢复画面，主动暂停时唤醒保持暂停。退出后焦点恢复到原卡片 |
| 包体 | 通用调试包通过 apksigner 校验。未签名 Release 不含合成媒体。两种构建均包含四个 ABI、140 个 Rust 运行依赖和 54 个 Gradle 制品的许可索引 |

新版遥控和待机复测使用四核、2 GiB 配置。API 24 为 1280 × 720、213 dpi，API 34 为 1920 × 1080、320 dpi。较早的最低版本对照使用 Android TV API 24 x86、1280 × 720、213 dpi、2 核、1536 MiB 的隔离模拟器，安装四架构调试包，单独用 `am instrument` 运行测试。合成 FLV 在此环境由 `OMX.google.h264.decoder` 和 `OMX.google.aac.decoder` 解码，Media3 首帧回调 250 ms，叠加弹幕可见。该样本未控制两台模拟器的负载，不能比较平台快慢。

### ARM32 转译抽测

API 34 的 Android TV x86 镜像提供 `libndk_translation.so`。在独立模拟器上用 `adb install --no-streaming --abi armeabi-v7a -r` 分别安装通用 TV 调试包和桥接测试包。用 `dumpsys package` 确认两个应用的 `primaryCpuAbi=armeabi-v7a`，另按常规安装 TV 测试包。下列命令在仓库根 PowerShell 执行。

```powershell
$serial = 'emulator-5582'
adb -s $serial shell am instrument --abi armeabi-v7a -w -r org.simplelive.bridge.test/androidx.test.runner.AndroidJUnitRunner
$cases = (@(
    'LibraryRefreshDeviceTest', 'TvFavoriteChannelsTest'
    'TvCoverDeviceTest', 'DirectoryDeviceTest#delayedRemovalKeepsNewCardAndTabFocus'
    'DirectoryDeviceTest#resumeKeepsFilterFocusUntilLastFavoriteIsRemoved', 'DirectoryDeviceTest#resumeKeepsTabAndRestoresFocusedHistoryCard'
    'JsonImportDeviceTest'
    'WebDavDeviceTest#writableZipRisksAndFullAddressReachableByRemoteBeforeUpload'
    'WebDavDeviceTest#tagDownloadWarnsBeforeRemovingMembershipWithoutDeletingAGroup'
    'WebDavDeviceTest#reviewSheetsRestoreWebDavFocusAndStopClosesBothWindows'
    'WebDavDeviceTest#identicalDownloadOnlyAllowsReturnAndReleasesPlan', 'WebDavDeviceTest#overLimitMergeStillAllowsSeparateReplacementConfirmation'
    'WebDavDeviceTest#confirmedMergeSurvivesStopAndLeavesNewWindowAlone'
    'WebDavDeviceTest#confirmedReplacementDrainsBeforeLibraryCloses', 'WebDavDeviceTest#stoppedPreviewIgnoresLateConfirmation'
    'WebDavDeviceTest#staleMergeReleasesPlanWithoutOverwritingNewerData', 'TvFlowTest#accountSyncAndBackupReturnToTheirSettingsRow'
    'TvFollowStateTest', 'TvChannelSnapshotTest'
    'LegacyTvDeviceTest', 'TvDemoFaultTest'
    'TvRoomSwitchTest'
) | ForEach-Object { "org.simplelive.tv.$_" }) -join ','
adb -s $serial shell am instrument --abi armeabi-v7a -w -r -e class $cases com.simple_live.tv.debug.test/androidx.test.runner.AndroidJUnitRunner
```

2026-12-20 实际完成 15 项桥接和 56 项 TV 检查。TV 包括 3 项 Hive 迁移、4 项导入和撤销后刷新、2 项跨页和唤醒后选台、2 项封面、4 项关注和预览重试操作、7 项连续切台和遥控操作、3 项待机与异步删除后的焦点检查、1 项设置菜单逐级返回、9 项 JSON 导入、9 项 WebDAV 确认及取消、4 项[播放故障](android-tv-faults.md)和 8 项同房切换。两项 HEVC 演示、单独开启的迁移检查和两个有条件的桥接测试均未计入。结束后用 `--abi x86` 重装并核对应用 ABI。安装 ARM32 和恢复 x86 时分别比较已安装的桥接包与 TV 应用包摘要，均与本机文件相同。转译只验证 ARM32 库加载与调用，无法代表真实 ARM 设备的硬解和性能。

API 24 访客播放虎牙时，按住下键并松开后会话从 1 变为 2，单次切台成功。一个默认画质样本的累计丢帧达到 930，手动选择六档中的第三档后短时观察为 0。此时应用 PSS 为 78,602 KiB，首页另一次采样为 56,926 KiB。上述采样时段和输入没有严格对齐，无法推算稳态丢帧率或达标结论。开启画质记忆再手选第三档，强制停止应用、重启并进入同一直播间，画质菜单仍选中第三档。

### ARM64 转译抽测

2026-12-20 在 API 33 Pixel Tablet 隔离模拟器运行。该镜像提供 `x86_64,arm64-v8a`，通过 `libndk_translation.so` 执行 ARM64 代码。为包含原生库的 APK 指定 ABI，安装后核对包管理器的 `primaryCpuAbi=arm64-v8a` 和已安装调试 APK 的 SHA-256。桌面启动器无需显示 TV 图标，仪器测试从自身入口打开本地样本。

```powershell
$s = 'emulator-5588'
$dir = 'target/android/build/app-tv/outputs/apk'
adb -s $s shell getprop ro.product.cpu.abilist
adb -s $s shell getprop ro.dalvik.vm.native.bridge
adb -s $s install --no-streaming --abi arm64-v8a -r "$dir/debug/app-tv-debug.apk"
adb -s $s install --no-streaming -r "$dir/androidTest/debug/app-tv-debug-androidTest.apk"
adb -s $s shell dumpsys package com.simple_live.tv.debug | Select-String 'primaryCpuAbi='
$cases = (@(
    'TvFavoriteChannelsTest', 'TvCoverDeviceTest'
    'DirectoryDeviceTest#delayedRemovalKeepsNewCardAndTabFocus', 'DirectoryDeviceTest#resumeKeepsFilterFocusUntilLastFavoriteIsRemoved'
    'DirectoryDeviceTest#resumeKeepsTabAndRestoresFocusedHistoryCard', 'JsonImportDeviceTest'
    'WebDavDeviceTest#writableZipRisksAndFullAddressReachableByRemoteBeforeUpload'
    'WebDavDeviceTest#tagDownloadWarnsBeforeRemovingMembershipWithoutDeletingAGroup'
    'WebDavDeviceTest#reviewSheetsRestoreWebDavFocusAndStopClosesBothWindows'
    'WebDavDeviceTest#identicalDownloadOnlyAllowsReturnAndReleasesPlan', 'WebDavDeviceTest#overLimitMergeStillAllowsSeparateReplacementConfirmation'
    'WebDavDeviceTest#confirmedMergeSurvivesStopAndLeavesNewWindowAlone', 'WebDavDeviceTest#confirmedReplacementDrainsBeforeLibraryCloses'
    'WebDavDeviceTest#stoppedPreviewIgnoresLateConfirmation', 'WebDavDeviceTest#staleMergeReleasesPlanWithoutOverwritingNewerData'
    'TvFollowStateTest', 'TvChannelSnapshotTest'
    'PlaybackPowerDeviceTest', 'TvAdaptiveOverlayTest'
    'TvFlowTest', 'TvDemoFaultTest'
    'TvRoomSwitchTest', 'RequestSlotTest'
) | ForEach-Object { "org.simplelive.tv.$_" }) -join ','
adb -s $s shell am instrument -w -r -e class $cases com.simple_live.tv.debug.test/androidx.test.runner.AndroidJUnitRunner
```

首次以触摸模式启动，系统先用一次方向键切换输入模式。10 项检查未找到预期的目录或控制栏焦点。复测时仪器明确进入方向键模式，核对「推荐」初始焦点后仍用两次下键进入卡片。7 项遥控器、4 项节能与生命周期、4 项播放故障均通过。

增加同房切换用例后，平板上有 3 项未能将焦点移到画质按钮。单独等待布局完成仍会失败，检查发现焦点移到了观看页下方的目录卡片。测试现在与应用的 `MainActivity.play` 一样隐藏目录，再向同一根布局加入观看页。等待控制栏完成布局后，每次按右键均核对焦点，3 项全部通过。新增首次失败记录与自动换线提示检查后，共有 4 项同房切换检查。遥控器能从第 1 条选到第 4 条，再选回第 2 条，暂停恢复后仍在第 2 条。另有 2 项请求初始化与取消检查，合计通过 21 项。2 项 HEVC 演示需显式开启，未计入该数字。独立的桥接测试包通过 10 项。

更新后在同一平板复测，TV 在此前 28 项检查（含迟到短按回归）上加入 2 项跨页和唤醒后选台、2 项封面、4 项关注和预览重试操作、8 项遥控操作、3 项待机与删除后的焦点检查、9 项 JSON 导入、9 项 WebDAV 确认及取消，累计 65 项通过。另通过 15 项桥接和 8 项手机应用检查，合计 88 项。TV 与手机安装包摘要分别与[本机调试包](mobile-progress.md#本机交付物)一致。

[桥接与重定位对照](android-notices.md#单架构体积抽测)和[手机版与分屏](android-mobile.md#平板转译与分屏)独立记录。验证限于 ARM64 库调用及应用逻辑。该设备没有模拟电视系统桌面或实体遥控器。

### 本机复测命令

在 Windows 环境初始化后执行以下工作区检查。常规 Android 任务见上文，F06 需按播放器文档单独启用。联网、屏幕捕获、旧端互通和特定硬件测试保留各自的运行条件。

```powershell
cargo fmt --all --check
cargo test --locked --release -p simple_live_sites
cargo test --locked --release --workspace
cargo clippy --locked --release --workspace --all-targets --all-features -- -D warnings
& ./apps/android/gradlew.bat -p apps/android -PoptimizedRust=true :app-tv:assembleDebug :app-tv:assembleRelease
```

[Android 检查工作流](../.github/workflows/android-tv.yml)只在对应路径的拉取请求或手动触发时运行，不参与桌面标签发布。在 Windows 主机用本地命令验证，未在 GitHub 上运行任务。

仍须在低端 ARM 盒子和电视上回归焦点、待机、硬解、长时播放、功耗与遥控器差异。未使用个人账号，未做真实双机同步、正式旧版覆盖安装、全站逐档线路组合或发行签名验证。模拟器不能作为物理硬解和功耗验收依据。
