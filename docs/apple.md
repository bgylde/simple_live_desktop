# iPhone 与 iPad 原生应用

[SimpleLive.xcodeproj](../apps/apple/SimpleLive.xcodeproj) 提供一个共享的 `SimpleLive` scheme。默认进入本机关注列表。推荐、分区、搜索、开播检查和进房由用户主动触发。原来的播放器、弹幕和绑定检查在“设置 → 播放器与弹幕示例”内，空白关注页也保留入口。iPhone 与 iPad 共用 Bundle ID `com.simplelive.app` 和版本 `0.1.0 (1)`，没有配置团队、商店身份或签名。当前范围不含 tvOS。

## 进度

2026-12-20 在 Windows x64 完成以下预检。本机缺少 Swift 编译器、Xcode、iOS SDK、模拟器和真机，**尚未验证 Apple 编译、链接、启动或实际播放**。

| 工作 | 已验证 | 待验证 |
| --- | --- | --- |
| P1-01 目标依赖 | 三个 Apple 目标的普通依赖各有 170 个不同包名，包含 simple_live_flv，未见 GPUI、player-ui、桌面密钥环。 | ring、SQLite、网络接口枚举的目标编译，以及系统框架和静态库链接。 |
| P1-02 绑定 | Windows Debug DLL 与静态 .lib 生成相同的 Swift、C 头和模块映射。Clang 的 C 与 C++ 语法检查通过。宿主用生成的 Python 绑定调用真实 Rust 函数，房间、Unicode、ARGB、弹幕批次、重复取消和独立错误均符合预期。 | Mac 上运行 Swift 契约，再在模拟器与真机检查导入、调用及释放。 |
| P3-01 HLS | Apple 公开样例清单曾响应 HTTP HEAD 200。合成回环样例的 13 个文件通过 GET 和 HEAD，目录、额外文件、越界路径与查询串四项均被拒绝。ffprobe 能读取 24 秒、640×360、H.264 和 48 kHz AAC。Windows 离线核对了画中画状态表的 10 条转换和 11 组事件序列。 | AVPlayer 首帧、声音、音画同步、失败恢复、画中画、系统中断和媒体服务重置。站点 HLS 暂未接入。 |
| P3-01 FLV | 宿主逐批解析 24 秒样例。600 个 AVC 包中有 12 个关键帧，AAC 有 1126 个包。还原长度前缀后全部 1726 包的轨道、长度与 SHA-256 均与 ffprobe 一致。 | Swift 的 Core Media 格式描述、样本封装、两路解码、时钟与退出释放。当前仅提供前台播放原型。 |
| P4-02 [弹幕回放](apple-danmaku.md) | 独立回放、视频样例和直播叠层共用 Core Text 绘制路径。宿主在七档合成输入下分别检查三种处理模式。 | 编译和执行 Swift 测试、真实字体测量、清屏停绘、屏幕同步、方向切换、空闲负载与功耗。 |
| P8-01 主页和直播间 | 22 份 Swift 文件通过 tree-sitter 语法解析。工程引用、配置清单、scheme 和绑定声明通过静态检查。Windows 宿主通过 Python 绑定验证实际 Rust 存储及受控 FLV 输入。 | Mac 上执行定时与手势逻辑测试。iPhone 与 iPad 编译、导航、旋转、连续调窗、键盘、手势、四站请求、直播音画、聊天、定时关闭、后台和中断。 |
| P3-01 / P8-01 直播暂停和中断 | Python 从 Swift 代码读取 15 条状态转换，用测试文件中的 15 组事件序列核对暂停意图与恢复条件。 | Swift 类型检查、执行合成断言、系统媒体按键、音频会话与真实中断通知顺序、切回前台及过期票据。 |
| P9-01 [本地文件交换与普通屏蔽词](apple-files.md) | 通过 Windows 宿主绑定完成四表 JSON 与 ZIP 往返、异常输入、冲突拒绝、词表编辑、清空后重开撤销、其他偏好保留和导入普通词后的弹幕过滤检查。 | Apple 文件选择、导出授权、键盘编辑、低存储、后台取消、多窗口、实际直播过滤与 Mac 逻辑测试。账号、局域网和 WebDAV 尚未接入。 |

共享接口新增的 HEVC 配置事件已列入生成签名检查。当前 Apple 样本缓冲只接受 AVC/AAC，遇到 HEVC 时停止。Windows 的语法解析不能发现 Swift 类型、并发隔离和 SDK 可用性问题。

## P8-01 使用路径

1. [主页](../apps/apple/SimpleLive/LiveHome.swift)提供关注、历史、推荐、分区与搜索。在线目录支持虎牙、斗鱼、哔哩哔哩和抖音。选择站点后可搜关键词，或输入该站房间号点“进房”。⌘F 打开搜索，⌘← / ⌘→ 用于有前后页的列表。目录网格根据可用宽度调整列数。远程封面只在开启选项后加载，使用无持久化 Cookie 的临时会话，按卡片像素宽度解码缩略图。
2. [目录模型](../apps/apple/SimpleLive/LiveDirectory.swift)按站点与房间号组合去重。关注和历史使用 Application Support 下的同一个 Rust SQLite 库，默认不自动联网。手动检查当前页开播状态时每批最多三个请求，不拉取播放票据。未检查或检查失败的项保留“待检查”。删除条目需确认。站点切换、页面离开和进入后台时取消旧请求，不用过期结果覆盖新页。
3. [直播间](../apps/apple/SimpleLive/LiveRoom.swift)请求规范房间与短期票据。默认选第一条非 HLS 线路，失败时可重试、换画质或选线路。站点需要验证时仅显示可用的预览信息。页面可关注或取消关注。历史默认开启，每次进入房间最多记录一次。iOS 17.4 起要求显示层就绪和时钟启动，更早系统以音视频均已入队并启动时钟为代理。该代理无法证明用户已经看到首帧。
4. 竖屏显示上方视频与下方控制、聊天。宽窗口使用视频与独立侧栏。全屏按钮、双击视频或 ⌃⌘F 切换布局，保留媒体实例。站点 FLV 仅接入前台播放。暂停或来电时释放当前流，按下文条件恢复。离开房间、进入普通后台或手动停止后需主动重新连接。设置里的 HLS 后台音频只控制固定样例。
5. [单路聊天订阅](../apps/apple/SimpleLive/RoomChat.swift)同时提供列表与屏幕弹幕。列表最多保留 180 条普通消息，展示最新一条仍有效的付费留言。手动拖动时暂停跟随，点“回到最新”恢复。屏幕弹幕沿用 Rust 排版、Core Text 栅格化和 CADisplayLink 按需刷新，工作线程忙时跳过新到的绘制批次。全屏隐藏列表，关闭两个入口或离开前台时取消互动。聊天中断不触发媒体重连。
6. 在“设置 → 导入与导出”选择[本地文件](apple-files.md)。可从单表 JSON 或 ZIP 中选择一张表预览、合并或确认整表覆盖，也能导出单表、四表备份或撤销最近一次导入或词表保存。
7. 从设置或直播间面板打开[普通屏蔽词](apple-files.md#手工编辑普通屏蔽词)，每行一个词。核对新增和移除数量后保存，清空需单独确认。直播间使用同一份词表过滤聊天、付费留言和屏幕弹幕，示例保留独立的合成过滤选项。

### 直播暂停、系统媒体键和音频中断

在[直播间](../apps/apple/SimpleLive/LiveRoom.swift)点“暂停”，或在全屏播放设置中点“暂停播放”。暂停会断开当前读取器、释放音视频渲染器、停聊天和弹幕，保留本房间的票据、线路、音量和定时截止时间。点“继续直播”只尝试一次原票据和原线路，用新读取器与新时钟从直播关键帧开始。暂停期间的内容不会补播。凭据过期或线路失效会显示错误，可手动重新连接。

[系统媒体控制](../apps/apple/SimpleLive/MediaSession.swift)在直播时钟启动后注册播放、暂停和切换按键。系统媒体信息只包含“Simple Live”、直播标志和播放速率。暂停保留按键，重新开流、停止、定时到期、离开房间或进入普通后台会注销本房间注册的处理器，清除媒体信息。已经排入主线程的旧按键必须匹配原来的注册标识。设置中的 HLS 样例继续使用 AVKit 控件。

| 事件 | 直播间处理 |
|---|---|
| 音频中断开始 | 记录直播时钟此前是否已启动，然后暂停。请求房间信息期间则取消请求，需手动重连。 |
| 收到中断结束和 `shouldResume` | 仅在中断前正在播放、未被用户或设备变更取消、房间仍有效且定时未到时尝试恢复一次。窗口暂时未激活时等待回前台。 |
| 断开原音频设备、用户暂停或选择“保持暂停” | 撤销恢复意图，后续系统许可不能触发播放。正常结束中断后可点“继续直播”。 |
| 中断结束没有恢复许可，或开始中断时尚未播放 | 保持暂停。若一直没有收到结束通知，可点“停止”再重新连接。 |
| 普通后台、换房、停止或定时到期 | 丢弃原票据和恢复意图。回前台或收到迟到通知均不自动开流。 |

### 直播间定时与全屏操作

- 点视频右上角的月亮，可设置 15、30、45、60、90 或 120 分钟后停止，重选从当前时刻重新计算。余时向上取整至分钟。切换线路或画质、调整窗口、临时中断和同房重连均保留截止时间。等待重连时可从房间信息区修改或取消定时。
- [房间控制](../apps/apple/SimpleLive/RoomControls.swift)使用 `ContinuousClock`，休眠计入耗时，系统时钟修改不改变截止时间。前台任务按下一次分钟数变化或到期时间休眠。进入普通后台时停止直播、取消计时任务，仅在页面内存保留截止时间。回前台、尝试重连或切线前重新检查是否已到期。过期任务需要匹配当前截止时间才可触发关闭。
- 定时到点、手动停止、取消进房请求和退出房间都会停止播放及聊天，取消请求，丢弃票据、倒计时和本房间的音画调节值。到点后显示已停止，保留页面供用户手动重连，不自动恢复。强制结束进程后不恢复定时，也不使用后台闹钟。
- 全屏时在画面左侧上下滑动调明暗，右侧调当前播放音量。顶部留 64 pt、底部 28 pt、左右各 36 pt 给控件和系统手势。剩余区域中间 20% 不响应调节，手指移动至少 12 pt 且纵向位移大于横向的 1.5 倍才响应。横滑没有快进或切台功能。取消手势撤销预览。全屏播放菜单还提供分档调节、还原、弹幕和停止操作。
- 亮度为视频层的局部遮光，范围 20% 至原画面。音量为本房间音频渲染器的 0% 至 100%，新线路在启动时钟前先应用该值。不会写入屏幕亮度或系统音量。手势不影响设置里的媒体样例。

### 当前直播限制

直播走 `PlaybackTicket.reader`、`StreamReader.open/read` 和 Rust FLV 解封装，每次切线路重新创建读取器，Swift 不接收播放直链或请求头。仅接受包含两条轨道、配置稳定且时间轴连续的 AVC 与 AAC-LC。首个视频关键帧的 DTS 作为共同原点，跳过该帧之前的音频。音频采样率和声道使用 Rust 解析的实际配置。网络读取与渲染分别排队，最多保留一个在途读取。18 秒内未启动音视频时钟则停止并提示重试。

[站点票据读取器](../crates/simple_live_ffi/src/playback.rs)对 HLS 只报告 `mpegts` 或 `fmp4`，并返回任意切分、每次至多 64 KiB 的连续压缩字节。[Rust 网络层](../crates/player-net/src/hls/mod.rs)负责分片与清单刷新，读取结果未携带清单、分片边界、时长或初始化映射。一次读取不能当作一个分片。现有 AVPlayer 样例需要可加载的 HLS 资源，Apple 样本路径只具备 FLV 解封装能力。站点 HLS 因此保持禁用，只有 HLS 的画质会提示更换。后续可通过共享核心提供受控的 TS 和 fMP4 解封装事件，把轨道配置、DTS、PTS、关键帧与时间轴变化交给样本渲染器，继续由 Rust 控制请求和取消。

HEVC、单轨、配置变化和时间轴跳变也会明确停止。系统媒体控制仅覆盖前台直播，锁屏转入普通后台后会释放。未接入直播画中画、后台听直播、自动切线、账号验证、局域网与 WebDAV。下一步优先用 Mac 验证两条离线路径和页面生命周期，再进行真机公开房间兼容性验证。本次开发未连接真实站点。

## 验证绑定

从仓库根目录运行。Windows 先执行 `& ./tools/prepare-windows.ps1`，命令中的 `python3` 改为 `python`。脚本使用 Python 3 标准库与 Clang。Rust 使用根目录的工具链和锁文件，UniFFI 生成器和运行时均固定为 0.30.0。

```sh
# 可选。先生成同一份 FLV 与 HLS，依赖带 libx264 的 FFmpeg
python3 tools/android-fixtures.py
cargo build --locked -p simple_live_ffi --features bindgen --bin simple-live-bindgen --lib
python3 tools/apple-bridge.py check
python3 apps/apple/Tests/check-live.py
python3 apps/apple/Tests/check-files.py
python3 apps/apple/Tests/check-danmaku.py
```

Windows 可追加 `--archive target/debug/simple_live_ffi.lib`，其他平台使用同一版 `libsimple_live_ffi.a`。脚本逐字节比对静态库和宿主动态库生成的接口。宿主检查写入 `target/apple/check/`。测试值对照 [Android BridgeContractTest](../apps/android/core-bridge/src/androidTest/java/org/simplelive/bridge/BridgeContractTest.kt)。旧请求连续取消两次，随后以非法页码检查取消优先级和新请求隔离。全部使用合成数据。

Apple、Android 和 HarmonyOS 的核心接口版本约定为 `2`，与应用版本、UniFFI 版本分别管理。[宿主检查](../tools/apple-bridge.py)要求 Swift 生成文件声明 `coreApiVersion() -> UInt32`，并通过同一宿主库的 Python 绑定核对 `core_api_version()` 返回整数 `2`，并核对导入预览的来源序号、合并与覆盖判定字段。在 Mac 的 Swift 契约程序和应用内离线绑定检查中，`BridgeContract.run()` 先验证 `coreApiVersion() == UInt32(2)`，不匹配时停止后续样例检查。更新接口后需重建宿主库并重新生成绑定。Windows 的宿主调用无法替代 Swift 运行测试。

FLV 检查先覆盖重复取消和文件头截断。有 `demo.flv` 时还会通过生成的 Python 绑定检查压缩包、格式配置、时间戳和序列结束。视频从 21 ms 起每 40 ms 一帧，音频从 0 到 24000 ms。找到 ffprobe 时另做逐包比对。缺少样例或 ffprobe 会明确提示跳过对应项。在 macOS 上，脚本还会执行 Swift 语法检查，把 [BridgeContract.swift](../apps/apple/SimpleLive/BridgeContract.swift)、[SampleReader.swift](../apps/apple/SimpleLive/SampleReader.swift) 和生成绑定链接到宿主静态库，运行 Swift 契约。有样例时统计实际创建的 CMSampleBuffer 数量。此步骤不驱动显示器或扬声器。

本次 Windows 运行了 `python -B -X utf8 tools/apple-bridge.py check --archive target/debug/simple_live_ffi.lib`、`python -B -X utf8 apps/apple/Tests/check-live.py` 和 `python -B -X utf8 apps/apple/Tests/check-danmaku.py --syntax`。语法检查复用 `target/apple/syntax` 中的 tree-sitter 0.27.0 和 tree-sitter-swift 0.7.4。离线目录测试使用临时库，验证四站同号独立、关注与历史去重、删除、重开和 49 条跨页读取。首次检查发现删除末页唯一项后 Rust 会自动折回上一页，Swift 现用前一页的 `hasMore` 校正页码。宿主按直播关键帧规则读取合成样例时，首个关键帧 DTS 为 21000 微秒，保留 600 个视频包和 1125 个音频包。原文件第一个音频包早于该关键帧，文件样例路径仍保留全部 1126 个音频包。

在 macOS 13 及以上可单独运行 [RoomControlsTest.swift](../apps/apple/Tests/RoomControlsTest.swift)，仅依赖 Swift 与 Foundation，不需要 Rust 绑定、站点或媒体样例。测试按单调时钟推进，覆盖换线与重新请求、后台跨过到期时刻、到期前一纳秒、重复回调、取消与重设、退出清理、手势方向和音画上下限。中断用例还检查非激活窗口不消费恢复请求、前台只消费一次、到期与后台撤销恢复。HLS 用例覆盖画中画还原与窗口激活的先后顺序、失败与超时、暂停状态不同步、媒体服务丢失和直接重置。Windows 上的 [check-live.py](../apps/apple/Tests/check-live.py) 只读取中断与画中画两张生产状态表和事件序列核对预期终态，未执行 Swift 断言、媒体框架或界面回调。

```sh
mkdir -p target/apple/check
xcrun swiftc -parse-as-library -target "$(uname -m)-apple-macosx13.0" \
  apps/apple/SimpleLive/RoomControls.swift apps/apple/Tests/RoomControlsTest.swift \
  -o target/apple/check/RoomControlsTest
target/apple/check/RoomControlsTest
```

Mac 上按上文生成 `demo.flv` 并执行 `tools/apple-bridge.py check` 后，还可使用本地数据实现的 `SampleInput` 读取接口，检查房间键、拒绝将 `mpegts` 和 `fmp4` 误送入 FLV 解析器、取消与关键帧对齐。该接口只要求受控流的 `open` 与 `read` 两个已有方法。Windows 未运行该 Swift 测试。

```sh
xcrun swiftc -parse-as-library -I target/apple/check \
  target/apple/check/simple_live_ffi.swift apps/apple/SimpleLive/LiveDirectory.swift \
  apps/apple/SimpleLive/SampleReader.swift apps/apple/Tests/LiveDirectoryTest.swift \
  target/debug/libsimple_live_ffi.a -framework Security -framework SystemConfiguration \
  -framework CoreFoundation -liconv -lz -lresolv -o target/apple/check/LiveDirectoryTest
target/apple/check/LiveDirectoryTest target/apple/check/DemoMedia/demo.flv
```

## Mac 构建

计划复现环境为 [Xcode 16.4、iOS 18.5 SDK 与 Swift 6.1](https://developer.apple.com/support/xcode/)，工程使用 Swift 5 语言模式，部署下限暂定 iOS/iPadOS 16。使用与当前 Mac 和 Xcode 匹配的模拟器。构建脚本不自动安装 SDK 或 Rust 目标。

| Xcode 平台 | 架构 | Rust 目标 |
| --- | --- | --- |
| iphoneos | arm64 | `aarch64-apple-ios` |
| iphonesimulator | arm64 | `aarch64-apple-ios-sim` |
| iphonesimulator | x86_64 | `x86_64-apple-ios` |

先确认所需目标已装。真机命令仅检查未签名构建。安装到设备需要另选开发团队、签名和可用的开发标识。

```sh
xcodebuild -version
xcrun swiftc --version
rustup target list --installed
cargo tree --locked -p simple_live_ffi --target aarch64-apple-ios --edges normal
plutil -lint apps/apple/Info.plist apps/apple/SimpleLive.xcodeproj/project.pbxproj
xcodebuild -list -project apps/apple/SimpleLive.xcodeproj
xcodebuild -project apps/apple/SimpleLive.xcodeproj -scheme SimpleLive \
  -derivedDataPath target/apple/simulator -configuration Debug \
  -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=NO build
xcodebuild -project apps/apple/SimpleLive.xcodeproj -scheme SimpleLive \
  -derivedDataPath target/apple/device -configuration Debug \
  -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO build
```

Intel Mac 将模拟器的 `ARCHS` 改为 `x86_64`。在装齐模拟器两个目标后可用 `ARCHS="arm64 x86_64"` 检查双架构。通过 Xcode 选择已安装的模拟器运行同一 scheme。

源文件编译前，[apple-bridge.py](../tools/apple-bridge.py) 根据 Xcode 的平台、架构和 Debug/Release 配置构建 Rust。宿主生成器单独编译，目标库不启用 CLI 特性。脚本从每个目标的 `libsimple_live_ffi.a` 提取接口，双架构仅在同平台且绑定完全一致时执行 lipo。真机和模拟器不混合。Swift、模块映射、头文件及静态库放在各自的 `DERIVED_FILE_DIR/Bridge`，中间 Rust 产物沿用 `CARGO_TARGET_DIR` 或仓库的 `target/`。脚本需要访问整个工作区和 Cargo 缓存，当前示例目标关闭 Xcode 用户脚本沙盒。

## 设置中的播放器与弹幕示例

- 默认输入为 [Apple 文档提供的 Bip Bop HLS](https://developer.apple.com/documentation/applenewsformat/video)。只在点击后由系统直接访问，仓库不打包该内容。应用不接收任意 URL，不转发账号、Cookie 或带签名的站点请求。
- Debug 模拟器可使用与 Android 一致的 [合成输入](../tools/android-fixtures.py)。需要含 libx264 的 FFmpeg。首条命令生成纯测试图和正弦波，并在 `target/android/demo.sha256` 记录本机校验值。Windows 本次清单 SHA-256 为 `600e2bb0860184d47763a24aee6d3ab4d6ae6644750a9e7440b262885b434ce9`。不同编码器版本的分片可能不同。

```sh
python3 tools/android-fixtures.py
python3 tools/apple-fixture.py
```

在 Xcode 的 Edit Scheme → Run → Arguments 勾选已预置的 `SIMPLE_LIVE_LOCAL_HLS=1`，重启示例后应显示“合成 AVC / AAC”。[回环服务](../tools/apple-fixture.py) 只绑定 `127.0.0.1:8765`，仅提供校验过的清单和 12 个分片，按 Ctrl+C 关闭。真机和 Release 忽略此开关。不放宽全局网络安全设置。

### 离线 FLV

先运行 `python3 tools/android-fixtures.py` 再构建 Debug。模拟器和真机都从应用包读取文件，无需回环服务。本次 Windows 的 `target/android/demo/demo.flv` 为 2,056,132 字节，SHA-256 为 `a11e8eceb50b7eafa60c594bfc4ebfdc1fe8f88c1aa4932560dd66a027c07296`。脚本检查 8 MiB 上限及本机清单，再暂存到 `DERIVED_FILE_DIR/Bridge/DemoMedia`。没有样例时可单测 HLS。非 Debug 配置跳过复制并隐藏入口。已在 Windows 单测暂存、样例缺失、非 Debug 排除与额外文件拒绝，还需在 Xcode 核实实际的资源复制。

[SampleReader](../apps/apple/SimpleLive/SampleReader.swift) 按最多 64 KiB 一批调用[共享解封装器](android-flv-bridge.md)，先读完待取批次再继续输入。它去掉 SPS 和 PPS 的 Annex B 起始码，用四字节大端长度替换每个视频 NAL 的起始码，按 AAC-LC 配置创建音频格式描述。Swift 临时指针只在同步调用期间有效。压缩数据复制到 Core Media 持有的缓冲区，音视频使用同一微秒时间基。本地文件入口仍严格校验固定样例的配置。

[SampleMovie](../apps/apple/SimpleLive/SampleMovie.swift) 使用 [AVSampleBufferRenderSynchronizer](https://developer.apple.com/documentation/avfoundation/avsamplebufferrendersynchronizer) 同步显示层和音频渲染器。串行队列按[渲染器的可写状态](https://developer.apple.com/documentation/avfoundation/avqueuedsamplebufferrendering)推进，等候时只保留当前样本及未处理的剩余批次。两路首包入队后启动时钟，本地文件的媒体时间到达末包结尾时结束。35 秒后样例仍未结束则报超时。直播入口不使用这项文件时长限制。

### 媒体服务与 HLS 画中画

直播间和媒体样例都监听音频服务丢失及重置。收到任一通知时释放现有读取器、渲染器与播放器。直播间同时取消取票和定时，清理互动、系统媒体键、票据及待恢复请求。服务丢失期间禁用播放和重新连接。即使系统只发重置通知，也要由用户重新发起播放。下次点击重新配置音频会话。

每次启动 HLS 样例会创建新的 AVPlayer 和 AVPlayerViewController。播放过程中，旋转、调整窗口和画中画使用同一对实例。停止时移除观察者和代理，取消切换超时任务，卸载播放项。到达主线程的回调要匹配当前控制器、播放器或播放项。音频中断开始时，页面状态和播放器即时状态均显示正在播放才允许记下恢复意图。若系统已先暂停，则保守地保持暂停。中断期间点“中断后保持暂停”或拔耳机可阻止自动恢复。

画中画启动或从后台还原窗口期间，最多等 5 秒确认转换。还原时若先收到画中画停止回调，会等候窗口回前台。启动失败、未按时转换或直接关闭画中画时，普通后台释放播放项，用户已开启的 HLS 后台音频沿用原偏好。计时依靠应用内任务，进程挂起时要等系统恢复调度才能执行清理。此机制仅用于设置中的 HLS 样例。

## 设备核验

[媒体会话](../apps/apple/SimpleLive/MediaSession.swift) 由页面的 StateObject 持有。AVPlayer 独占 HLS 请求、时钟和缓冲。站点票据只向宿主提供受控字节读取，不能直接交给需要地址的 AVPlayer。当前两个测试源均为样例，无法据此判定四站直播兼容性。

直播间控件需另在具备可用 FLV 线路的 iPhone 和 iPad 上验证。先记录系统音量与屏幕亮度，然后调暗画面、设为静音，反复切换全屏、旋转、调整窗口和更换线路。确认切线瞬间没有短暂放音、系统值不变，边缘返回和底部系统操作不触发调节。退出后重新进房，检查音画已还原。测试设定、重置和取消倒计时，分别在到期前后回到前台。确认到期时能停止在途画质请求、播放和聊天，不发生旧任务重连。验证后台没有按分钟的定时唤醒。这些项目尚未实测。

直播间中断和系统按键另需在真机做以下核验，目前均未执行。

1. 分别在直播播放、用户已暂停、仍在起播时触发音频中断。记录进入非激活状态、进入后台、系统中断开始和结束、恢复许可的顺序。仅此前已播放且满足恢复条件的房间应出现一次新读取和一次音频启动，原音频不得重叠。
2. 用耳机按键和控制中心暂停、继续及切换，检查媒体标题仅显示应用名。暂停后拔耳机，在中断中点“保持暂停”，或在获准恢复后、窗口激活前断开耳机。每次均应保持静音，聊天与绘制停止。
3. 在等待恢复时分别测试切后台、定时到期和退出房间。确认媒体信息被清除，旧控制事件不能打开原房间。切回前台、切线和进入 HLS 样例后检查没有重复注册。另测过期票据提示和手动重连。

以下步骤用于设置中的媒体样例。

1. 从设置进入播放器与弹幕示例，离线核对房间、两条聊天及绑定结果。点击播放，记下系统、机型、输入、首次声音和首帧就绪时间。屏幕数值从更换播放项前计到 [AVPlayerViewController 首帧就绪](https://developer.apple.com/documentation/avkit/avplayerviewcontroller/isreadyfordisplay) 回调，实际屏幕呈现和音画偏差需另测。
2. 反复旋转、进入全屏、缩放 iPad 窗口。检查原播放项与时间线连续，网络跟踪中没有第二条并行媒体会话。核对内容可滚动和系统控制可达。
3. 用系统控件暂停后触发来电、拔耳机，再在播放状态重复。按 [系统中断提示](https://developer.apple.com/documentation/avfaudio/handling-audio-interruptions) 核对只有此前播放且允许恢复时才继续。耳机断开、用户暂停或明确停止均应阻止自动恢复。重点记录暂停回调与中断通知的先后。
4. 在支持的真机用 [AVKit 画中画控件](https://developer.apple.com/documentation/avkit/playing-video-content-in-a-standard-user-interface) 进入、回到原窗口、关闭以及模拟启动失败。检查原控制器是否复用。默认进入普通后台时释放播放项，开启“允许 HLS 后台音频”后检查锁屏播放、暂停、媒体标题和前台恢复，分别记录视频解码和网络流量。
5. 停止回环服务或断网，确认显示可重试状态。停止播放后检查音频会话、观察者和媒体请求的释放。窗口调整、回到前台及已过期通知都不应重新启动已停止的播放。
6. 断网后点“播放本地 FLV · 24 秒”，核对画面、声音、末帧与自然结束。iOS 17.4 及以上记录[显示层首帧就绪](https://developer.apple.com/documentation/avfoundation/avsamplebufferdisplaylayer/isreadyfordisplay)，更早版本保留空值。测试快速停止再开、旋转、切到后台、音频中断和耳机断开。确认本地样例停止后音频会话释放，HLS 可单独启动。当前正弦波可查有无声和断续，测量实际音画偏差还需带同步标记的输入和真机采集。
7. 在受控测试设备上分别于 HLS 播放、画中画启动或还原、音频中断和本地 FLV 播放期间重置媒体服务。确认画中画和旧画面消失、恢复意图清空、没有旧回调重新启动媒体。手动播放新样例后检查首帧、声音和系统控件。直播间另核对取票中、已播放、已暂停三种状态下的重置和手动重连。以上真机项目尚未执行。
