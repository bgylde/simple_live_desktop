# Android 移动端统一回归

本轮在 Windows 上使用只读、无快照的独立模拟器和 Debug 包。账号与列表只用空白配置、内存库及合成数据。实播从各站推荐页选取公开房间，记录播放和消息计数，不保存账号资料、房间地址、直播内容或聊天文本。

## 公开房间实播

Android 15 手机模拟器，1080 × 2340，440 dpi。用同一次播放尝试的首帧回调、可见且有效的 Surface、解码尺寸和持续提交帧数确认出画。普通聊天与画面中活动弹幕分别取峰值，二者都大于零才算弹幕通过。以下是抽测结果，首帧耗时和消息数量会随直播间与网络变化。

| 平台 | 解码尺寸 | 首帧回调 ms | 观察期新增帧 | 聊天峰值 | 弹幕峰值 |
| --- | --- | ---: | ---: | ---: | ---: |
| 哔哩哔哩 | 1280 × 720 | 1118 | 69 | 25 | 6 |
| 斗鱼 | 1920 × 1080 | 2038 | 58 | 19 | 5 |
| 虎牙 | 1920 × 1080 | 994 | 86 | 40 | 6 |
| 抖音房间一 | 720 × 1280 | 1155 | 713 | 0 | 0 |
| 抖音房间二 | 1280 × 720 | 1435 | 618 | 0 | 0 |
| 抖音热门房间 | 1280 × 720 | 875 | 616 | 0 | 0 |

斗鱼最初唯一的 `hw-h5` 线路因 302 跳转被拒，修复后仅该线路可使用实测的 `livehwc4.com` CDN，继续要求 HTTPS 并移除原站请求头。修复后用同一 x86_64 包复测四站热门房间，哔哩哔哩、斗鱼和虎牙均在首次尝试出画，分别观察至少 3 秒。

抖音另外两间来自首轮抽测。每间至少观察 25 秒，能持续播放，未收到普通聊天。热门房间复测时首选线路跳转到未允许的域，播放器自动换线成功。Windows 访客对照中，6 次续取的游标持续前进，解码前的消息类型不含 `WebcastChatMessage`。合成协议样本覆盖聊天解析和去重。保留实播测试的失败断言，便于后续有普通消息时复测。

## 自动化检查

Windows 上执行 `cargo fmt --all --check`、`git diff --check` 和 Rust 全工作区 release 测试。893 项通过，90 项按各自的 `ignore` 条件跳过。Dart SDK 回环单独运行通过。

Android 的 153 项 JVM 测试通过，包含移动端 11 项、播放器 115 项和弹幕 27 项。Lint 没有错误，仍有 48 条警告、4 条提示，涉及 SDK 与依赖版本、Kotlin 风格、后台播放唤醒锁时限等。后台听直播验证了暂停和停止，未做长时间功耗检查。

最终四架构 Debug APK 的签名、16 KB 对齐、随包声明与构建信息校验通过，桥接测试包的原生库匹配。平板安装后的文件摘要与交付包一致。四站实播使用相同站点修复的 x86_64 包，之后另改了窄屏账号提示。


## 页面与数据

- 在 Android 15 手机上分组验证 29 项移动端检查和 13 项桥接检查。覆盖本地 FLV/HLS、旋转、画中画、手动暂停与后台恢复、听直播和媒体键、定时关闭、弹幕与付费留言开关、节能降帧、账号页和安全存储。
- B 站实际加载官方登录页、在无会话时点击完成、返回、申请扫码登录后取消。Cookie 输入取消后重新打开为空，错误字段被拒绝，空存储恢复保持未登录。使用合成凭据验证会话核验、过期、身份不匹配和损坏的加密存储。抖音用合成值验证多字段拒绝、单字段加密保存、删除前取消和确认清除。斗鱼与虎牙沿用访客模式。
- 关注和历史用合成房间测试同号跨平台隔离、筛选、标签分配与排序、导入确认、取消删除与清空历史、历史搜索、刷新限流和切台。修复已查房间重复刷新、短时间重进时自动重试限流请求，以及快速保存自定义并发数写回旧值。
- 配置及远程房间验证选择性导入、排除连接信息、拒绝旧连接和异常成员、确认发送及收到后手动合并。修复异常成员列表仍能沿用旧状态的问题。局域网预览覆盖建议能取消、合并和撤销。WebDAV 上传取消后须重新预览并再次确认。Android 对话框使用合成数据与离线传输，Rust 与 Dart SDK 另跑 HTTP 回环互通。

## 窗口与设备

- 手机另查 320 dp 窄屏首页和搜索页。进一步缩至 320 × 568 dp 发现账号校验反馈在屏幕外，已把进度和结果放在标题下方，并为结果添加无障碍播报。
- Pixel Tablet 模拟器为 Android 13，2560 × 1600，320 dpi。最终包验证 30 项移动端检查及 13 项桥接检查。另以独立进程分两次运行抖音访客存储测试，确认冷启动恢复和清除均成功。在 320 × 568 dp 下复测 3 项本地账号交互均通过。检查首页多列网格、侧栏导航和「我的 → 数据同步」双栏。在系统分屏中将同步页依次缩至 635 和 432 dp，保留所在页面，导航由侧栏切换为底栏。
- 平板以本地 FLV 播放，使用系统分屏从 1280 dp 切到 635 dp、838 dp，再恢复全宽。视频容器分别为 1720 × 1230、1270 × 659、1076 × 1230、1720 × 1230。确认两次分屏切换和恢复过程中 Activity 处于 resumed，视频视图和 SurfaceView 实例相同，画面和合成弹幕继续刷新。
- Pixel Fold 模拟器为 Android 15，420 dpi。外屏 1080 × 2092，内屏 2208 × 1840。AOSP 镜像有设备姿态但未声明折痕位置，测试在该只读实例中设置 `display_features` 为 `fold-[1104,0,1104,1840]`，结束后删除。通过系统铰链传感器切换 90° 和 180°，另用系统折叠指令切换外屏。模拟器切换内外屏后偶有两个显示面板都关闭的情况，需休眠再唤醒。
- 检查竖铰链两侧的推荐和分类，旋转至桌面姿态检查键盘弹出时搜索框移到上半屏，收起后回到下半屏，合盖后输入保留。合成 FLV 画面在外屏、书本、桌面三种状态下使用相同的视频视图和 SurfaceView，容器分别为 1080 × 607、1104 × 1364、1840 × 905。休眠唤醒后播放有重新尝试。另跑 8 项播放及弹幕检查和 3 项布局与同步弹窗检查。

## 复测命令

按[移动端构建指南](android-mobile.md#本机构建与运行)准备 Android SDK、JDK 和独立的空白模拟器，在仓库根目录运行。单独跑账号测试前确认模拟器没有保存过个人账号。带 `guestNetwork` 的用例会向 B 站请求登录页和扫码入口，测试不会提交真实凭据。公开房间测试按需逐站执行，遇到限流即停止。

```powershell
& ./tools/prepare-windows.ps1
cargo test --offline --locked --release --workspace -j 1
cargo test --offline --locked --release -p simple_live_sync dart_sdk_http_interop -- --ignored
& ./apps/android/gradlew.bat -p apps/android -PoptimizedRust=true --max-workers=2 `
    :app-mobile:assembleDebug :app-mobile:assembleDebugAndroidTest :core-bridge:assembleDebugAndroidTest `
    :app-mobile:testDebugUnitTest :core-player:testDebugUnitTest :core-danmaku:testDebugUnitTest :app-mobile:lintDebug
python -X utf8 tools/android-verify.py --app app-mobile

$serial = 'emulator-5594'  # 替换成专用模拟器的序列号
$apk = 'target/android/build/app-mobile/outputs/apk'
adb -s $serial install --no-streaming -r -t "$apk/debug/app-mobile-debug.apk"
adb -s $serial install --no-streaming -r -t "$apk/androidTest/debug/app-mobile-debug-androidTest.apk"
$runner = 'com.simple_live.app.debug.test/androidx.test.runner.AndroidJUnitRunner'
adb -s $serial shell am instrument -w -e isolatedMobile true -e guestNetwork true `
    -e notClass "org.simplelive.mobile.MobileGuestPlaybackTest,org.simplelive.mobile.VisitorRestartTest" $runner
foreach ($step in @("save", "restore")) {
    adb -s $serial shell am force-stop com.simple_live.app.debug
    adb -s $serial shell am instrument -w -e isolatedMobile true -e visitorRestart $step `
        -e class org.simplelive.mobile.VisitorRestartTest $runner
}
$site = 'douyu'  # bilibili、douyu、huya、douyin
adb -s $serial shell am instrument -w -e publicSite $site -e class org.simplelive.mobile.MobileGuestPlaybackTest $runner
```

## 验证边界

额外尝试在手机模拟器的 TV 宿主跑共享对话框，遇到遥控器默认焦点断言失败后停止。移动端的局域网和 WebDAV 对话框已在手机、平板及折叠屏用触摸交互单独验证。TV 焦点行为仍需在 TV 环境判断。

## 留待手测

真实账号的网页、扫码和 Cookie 登录成功、登录后画质与关注导入，真实 ttwid 的站点行为，真实 WebDAV、远程中继和两台设备之间的局域网传输，以及实体机的铰链上报、软硬解表现与长时间功耗。本轮不需要向日志或聊天提供任何登录材料。
