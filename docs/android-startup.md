# Android TV 离线启动与首帧采样

这里保留两组独立的调试包采样。[系统冷启](#复测)直接启动本地频道目录或 FLV 播放页，观察首次绘制和播放器初始化。[首页首键响应与遥控进房](#首页首键响应与遥控进房)从本地目录发出方向键和确认键，观察焦点变化与首帧。两组的启动方式、计时起点和构建都不同，分开统计。两组均不含站点解析、取票和网络等待，无法据此判定第 9 章的线上体验或实体电视性能达标。

## 复测

2026-12-20 在 API 24 x86 TV 模拟器上交错完成 20 次目录和 20 次 FLV 冷启，均通过。另有一对烟测不计入统计。全部播放样本为 Media3，首个会话的首次尝试。API 24 没有输出 LaunchState，每次用 `am start -S -W` 明确停止旧进程再启动。前几轮与 ARM64 包构建共享 Windows 主机，保留了慢样本。

历史报告为 `target/android/startup/20261219T204341952859Z-api24.json`，当时 TV 调试包的 SHA-256 为 `29dc9f0eac45d0a638b2c6b21e42b4173fc0f430b905b76ed15680f644d2cd0a`。两组使用同一份 FLV，摘要见下文。

| 计时项 | 有效数 | 排除数 | 中位数，毫秒 | P95，毫秒 |
| --- | ---: | ---: | ---: | ---: |
| 本地目录首次绘制 | 20 | 0 | 626 | 908 |
| 本地播放页首次绘制 | 20 | 0 | 474 | 1,286 |
| 视频首帧提交 | 20 | 0 | 128.5 | 160 |
| 视频首帧呈现代理 | 20 | 0 | 183 | 327 |
| 视频首帧回调 | 20 | 0 | 183.5 | 331 |

使用已安装本仓库 TV debug 单 APK 的专用测试设备，保持前台可见、屏幕常亮、无人操作且无其他测试进程。调试包会播放合成音频，脚本保留系统音量、账号和现有应用设置。每次启动会强制停止此调试包，最后也会将其停止。脚本不安装应用、不清空数据、不发按键，不访问站点或导出应用私有文件。

从仓库根目录使用 Python 3 运行。下面的序列号仅为示例，须替换为实际目标。可用 `--adb` 指定可执行文件路径。

```powershell
python -B benchmarks/android/startup.py --self-test
python -B benchmarks/android/startup.py --serial emulator-5584 --rounds 1
python -B benchmarks/android/startup.py --serial emulator-5584
```

第一条命令只解析内置样本。第二条做一轮烟测。第三条各采集 20 次，奇数轮先目录，偶数轮先 FLV。每个样本结束时将测量值及最新汇总写入 `target/android/startup/<UTC>-api<级别>.json`。正式记录应检查两个分组的 `attempts` 均为 20，保留首轮和失败样本。发生失败时脚本以非零状态结束。记录同时注明模拟器或真机、宿主负载与同机并发任务，重复测试前恢复到相近热状态。

## 固定输入与确认

脚本只操作 `com.xycz.simple_live_tv.debug/org.simplelive.tv.MainActivity`。先检查设备上调试包的 `DEBUGGABLE` 标志、单 APK、DEX 中的本地入口和诊断标记，再核对 `assets/demo.flv` 与 [固定素材摘要](../benchmarks/android/media.sha256)。结果保留实际安装包和 FLV 的 SHA-256、系统 API 与 ABI。此步骤发生在采样前，会预读 APK，文件系统和系统服务没有清缓存。

| 参数 | APK 内输入 | 启动后的确认条件 |
|---|---|---|
| `--es demo channels` | 两页本地频道，每页 32 个 | 调试包界面存在“本地频道 1” |
| `--es demo flv` | 24 秒 640×360、25 fps 的 AVC/AAC 合成流，附带演示弹幕 | 调试包诊断显示会话 1、尝试 1、实际后端、FLV 和首帧回调 |

每次都执行 `am start -S -W -n <上述组件> --es demo <参数值>`。启动后才用 UIAutomator 在内存筛选当前包的显示文字，最多读取三次。FLV 启动后先等待一秒再读取，减少与首帧解码的竞争。设备序列号、界面 XML、诊断原文、APK 原件和系统原始输出均不写入报告。脚本沿用测试设备已有的播放和弹幕设置，比较时请核对样本中的 `backend`，不同后端应分开复测。

## 指标与限制

| 字段 | 单位和定义 |
|---|---|
| `ttid_ms` | `am start -W` 的 `TotalTime`，系统报告的首屏显示时间。若系统报告 `LaunchState` 则要求为 COLD。低版本没有此字段时记录 `cold_reported=false`，仍执行 `-S`。 |
| `wait_ms` | 系统命令的 `WaitTime`，独立保留，无法获得时为空。 |
| `start_host_ms` | 主机单调时钟测得的整条启动命令耗时，包括 ADB、停止进程、系统等待和传输。 |
| `verify_host_ms` | 启动命令返回之后的主机验证耗时，包括 FLV 固定等待、界面检查及重读。无法据此精确测出目录内容何时到达。 |
| `submitted_ms` | [播放器计时](../apps/android/core-player/src/main/java/org/simplelive/player/Input.kt)从本次播放尝试创建到首次提交。Media3 使用视频帧元数据监听，MediaCodec 与 RustFLV 使用提交解码输出给 Surface 的时间。 |
| `render_proxy_ms` | 同次尝试到首帧回调携带的呈现时间戳。Media3 使用 `renderTimeMs`，MediaCodec 路径使用帧渲染回调时间戳。仅接受在启动与收到回调之间的时间戳。 |
| `callback_ms` | 同次尝试到播放器收到首帧回调的时间，可能包含回调队列调度延迟。 |

进程启动和播放器的计时起点不同，过程有重叠，不能把两组数字相加。提交、呈现代理和回调独立记录，无法读取时保留空值。呈现代理不能证明实体显示器已经发光。

每组记录尝试次数 `attempts` 与失败数 `failures`。启动失败、非冷启、缺少有效 TTID、入口不符、无法读取界面、播放器重启或缺少首帧回调均计失败。发生播放器重试时保留实际尝试号，避免把重试成功的短耗时混入首轮。分位数采用成功样本中有该读数的子集，分别报告 `n`、`excluded`、中位数和最近秩 P95，即排序后第 ⌈0.95 × n⌉ 个。只有呈现时间缺失、回调有效时，该样本可计入回调统计，呈现统计单独排除。样本不足与失败数量应随结果一并报告。

## 首页首键响应与遥控进房

2026-12-20 在 API 24 x86 TV 模拟器上，**进程启动至首键焦点变化的 P50 为 834.5 毫秒，P95 为 930 毫秒**。**确认本地频道至首帧回调的 P50 为 384 毫秒，P95 为 437 毫秒**。窗口为 1280×720，系统报告刷新率为 60 Hz。全部进房样本使用 Media3 和 `OMX.google.h264.decoder`。两组各 20 次尝试，失败和缺测均为 0，另一次单轮烟测独立保存。

| 组别与计时范围 | 报告字段 | P50，毫秒 | P95，毫秒 | 最大值，毫秒 |
|---|---|---:|---:|---:|
| 首页，进程启动到发起 Activity 启动请求 | `process_to_activity_ms` | 195.5 | 227 | 244 |
| 首页，进程启动到首张卡片预绘制 | `process_to_content_ms` | 460 | 531 | 537 |
| 首页，进程启动到焦点变化 | `process_to_focus_ms` | 834.5 | 930 | 949 |
| 首页，Activity 启动到首张卡片预绘制 | `activity_to_content_ms` | 266.5 | 300 | 304 |
| 首页，Activity 启动到发送右键 | `activity_to_key_ms` | 621 | 701 | 703 |
| 首页，Activity 启动到焦点变化 | `activity_to_focus_ms` | 623 | 703 | 705 |
| 首页，发送右键到焦点变化 | `key_to_focus_ms` | 2 | 3 | 3 |
| 进房，确认键到播放尝试开始 | `confirm_to_attempt_ms` | 77 | 88 | 95 |
| 进房，播放尝试开始到首帧提交 | `attempt_to_submit_ms` | 284 | 315 | 354 |
| 进房，播放尝试开始到首帧呈现代理 | `attempt_to_render_ms` | 309.5 | 351 | 393 |
| 进房，播放尝试开始到首帧回调 | `attempt_to_callback_ms` | 310.5 | 352 | 396 |
| 进房，确认键到首帧呈现代理 | `confirm_to_render_ms` | 383 | 436 | 488 |
| 进房，确认键到首帧回调 | `confirm_to_callback_ms` | 384 | 437 | 491 |

本机报告为 `target/android/tv-input/20261219T233419965930Z-api24.json`。文件名使用 UTC，文中日期按北京时间记录。以下 SHA-256 对应本次历史样本，重建 APK 或重新采样后应以新报告为准。

| 本次输入与输出 | SHA-256 |
|---|---|
| TV 调试 APK | `a99241dc231ee777b67525b47538bc913bab6ec6c1688b037f828ab6c0ff5947` |
| 仪器测试 APK | `7a0201f07d5909fc162f3715559182d966eda28eecaf96cbfba955ee9e3d296b` |
| 两次采样共用的 `assets/demo.flv` | `a11e8eceb50b7eafa60c594bfc4ebfdc1fe8f88c1aa4932560dd66a027c07296` |
| 20 轮遥控计时 JSON | `4f42ea5f2cb45ef6dda97236cd0cba85e973afcebd713d376a0bffc5027e8a6e` |

### API 34 通用包复测

2026-12-20，Android 14 x86 TV 模拟器，1920×1080、60 Hz。关闭其他测试模拟器，未同时构建。使用本地合成频道、Media3、`c2.goldfish.h264.decoder`，20 轮交错运行，首页与进房共 40 次独立启动，失败与缺测均为 0。设备未接入功率或温度采集。

| 计时范围 | P50，毫秒 | P95，毫秒 | 最大值，毫秒 |
|---|---:|---:|---:|
| 进程启动至请求 Activity | 290 | 322 | 345 |
| 进程启动至首张卡片预绘制 | 696 | 744 | 777 |
| 进程启动至焦点变化 | 1451.5 | 1514 | 1548 |
| 请求 Activity 至首张卡片预绘制 | 404 | 427 | 432 |
| 请求 Activity 至发送右键 | 1158 | 1188 | 1195 |
| 请求 Activity 至焦点变化 | 1163.5 | 1194 | 1203 |
| 右键至焦点变化 | 6 | 7 | 8 |
| 确认进房至开始播放尝试 | 89 | 91 | 92 |
| 播放尝试至首帧提交 | 566.5 | 608 | 628 |
| 播放尝试至首帧呈现代理 | 595 | 648 | 656 |
| 播放尝试至首帧回调 | 600 | 658 | 713 |
| 确认进房至首帧呈现代理 | 685 | 733 | 748 |
| 确认进房至首帧回调 | 689 | 750 | 798 |

进程启动至遥控焦点变化的 P95 为 1514 毫秒，超过文档中的 1,500 毫秒参考值。该项包括测试框架初始化、Activity 同步启动以及等待系统窗口就绪。右键注入至焦点回调的 P95 为 7 毫秒。两台模拟器的镜像、样本包和负载不同，这两组测量不能直接推算代码变化带来的时延差异。

报告 `target/android/tv-input/20261219T235638700792Z-api34.json` 的 SHA-256 为 `b6bddddb51f68082d3e4fe0668c3eff175a45fd86245a88215fa964d4b15a68f`。应用为 `4b1c888cd2561c5ec3985c3d4c8299f13956caff1ee8540f11ede7801edfe465`，仪器测试包为 `2b7eaee2574302b11a0fc22df0e96e7ea39ab1acb8342581c7f1b0f7de30d9ca`。FLV 与上表一致。

### 封面按需加载后复测

2026-12-20，继续使用 API 34 x86、1920×1080、60 Hz 的 TV 模拟器。只保留这台测试设备，无并行构建。两组各完成 20 次，失败、缺测均为 0。进房仍使用本地合成 FLV、Media3 和 `c2.goldfish.h264.decoder`。

| 计时范围 | P50，毫秒 | P95，毫秒 |
|---|---:|---:|
| 进程启动至卡片预绘制 | 639 | 648 |
| 进程启动至焦点变化 | 1401.5 | 1430 |
| 右键至焦点变化 | 6 | 7 |
| 确认进房至首次播放尝试 | 92.5 | 101 |
| 确认进房至首帧呈现代理 | 703.5 | 749 |
| 确认进房至首帧回调 | 712 | 783 |

本轮进程启动至首键焦点变化的 P95 在 1,500 毫秒参考值内。此值含测试框架初始化和窗口等待。合成卡片不需要联网取图，两个版本还包含其他改动，无法据此单独量化封面优化的收益，也无法推算真实站点或实体电视的响应时间。

报告 `target/android/tv-input/20261220T002132176641Z-api34.json` 的 SHA-256 为 `c2511c68da5e96a4cfe85fe5d07e06815a9a8c83b43f4eeb94d2b026068e1fa8`。应用为 `d9a0e3e73c370756add172c466bdafa842e2da0d547f09a574329efe264976ca`，仪器测试包为 `b93899f3c6459142994811224730e5745e958b0362e48cc028126c5cca34ae70`。

### 复测遥控操作

使用 API 24 及以上的专用本地模拟器，预装同一次构建的 TV 调试包与仪器测试包。保持应用前台、屏幕常亮，记录后端、热状态与宿主负载。测试保留应用数据、设置与系统缓存。将下例序列号换成目标模拟器的序列号。第一条仅执行离线解析测试，后两条分别做单轮烟测和 20 轮正式采样。

```powershell
python -B -m unittest discover -s benchmarks/android -p test_tv_input.py
python -B benchmarks/android/tv_input.py --serial emulator-5584 --rounds 1 --check-build
python -B benchmarks/android/tv_input.py --serial emulator-5584 --rounds 20 --check-build
```

[采样脚本](../benchmarks/android/tv_input.py)记录两个已安装 APK 的 SHA-256。`--check-build` 还核对 `target/android/build/app-tv/outputs/apk/` 中对应的调试包、测试包和调试包内的固定素材。省略此参数时不验证本机构建和素材。奇数轮先 `home` 后 `enter`，偶数轮顺序相反。每个样本先停止 TV 调试包，再单独运行一次 [TvInputTimingTest](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvInputTimingTest.kt)，通过 `-e tvInputTiming home` 或 `-e tvInputTiming enter` 启用。未指定时该测试跳过。正式采样共启动 40 个独立测试进程，脚本检查进程起点递增。

### 计时边界和异常

- **首页**使用设备单调时钟。进程起点取 `Process.getStartElapsedRealtime()`，包含仪器和 JUnit 初始化。Activity 起点取已启动的测试进程首次调用 `startActivitySync` 前。首张本地卡片已绑定、可见且有尺寸时记录首次预绘制，不能由此推断屏幕已显示。窗口取得焦点且“推荐”获焦后，记录发送遥控右键前的时间，用主线程焦点回调确认从“推荐”移至“分类”。启动到焦点变化含同步启动、等待窗口和准备按键的时间。右键耗时只覆盖注入至焦点回调，不含实体遥控传输和焦点动画。
- **进房**另起进程重复首页步骤，再用方向键回到“推荐”并选中本地频道 1。从发送确认键前计时，读取播放器的 `Metrics.startMs` 和首次尝试的首帧时间。先在同一样本内计算从确认键到首帧的时长，再求分位数。进房组的首页读数单独保留，未并入首页组。仅接受首个会话的首次尝试、FLV 正常播放且解码器已识别的样本。回调后另用 PixelCopy 核验 32×18 采样块中有超过 12 种颜色，不保存像素。计时终点取播放器时间戳，不附加状态轮询、PixelCopy 或 ADB 回传时间。此检查不能确定物理屏幕亮起的时刻。
- **统计**每个样本后更新 `target/android/tv-input/<UTC>-api<级别>.json`。保留首轮、慢值和失败样本。焦点错误、超时、进程未更新、播放重试或画面校验失败等计入 `failures`，有失败时脚本以非零状态退出。成功样本的每项指标独立统计有效数 `n` 和缺测数 `missing`。P50 取中位数，P95 取最近秩，20 项齐全时为升序第 19 项。复测时核对两组 `attempts` 及各项有效数，分开比较不同调试包、播放后端和解码器。

## 首次并发加载原生库

2026-12-20 在 API 24 x86 上，单独从新进程运行 `TvRoomSwitchTest` 时三项检查都停在进房阶段。线程栈显示存储线程首次构造 `RustBuffer` 时等待 JNA 的 `FFIType`，请求线程正在注册原生方法，初始化同一类型时等待另一个线程持有的锁。此前进入首页或先运行其他测试会让原生库提前完成加载，无法复现这次卡死。

站点、资料库、离线弹幕和自研 FLV 的工作线程现在先调用 UniFFI 生成的 `uniffiEnsureInitialized()`。JVM 对同一类只执行一次初始化。取消请求不需等待原生注册，初始化返回后仍检查取消状态。账号页首次读登录状态也改由后台请求完成。

使用独立 x86 调试样本包，API 24 和 34 各从新进程完成 5 轮并发初始化。每轮同时打开内存库和四个请求，要求在 12 秒内完成原生正则校验、读取空库并逐个返回。另将三项[同房切换](android-tv.md#同房切换与取消)用例作为新进程内首批测试，两台模拟器均通过。该检查只比较是否完成，未并入上面的启动性能数据。

```powershell
$device = "emulator-5584"
foreach ($round in 1..5) {
    adb -s $device shell am force-stop com.xycz.simple_live_tv.debug
    adb -s $device shell am instrument -w -e class 'org.simplelive.tv.RequestSlotTest#coldLibraryAndParallelRequestsFinish' com.xycz.simple_live_tv.debug.test/androidx.test.runner.AndroidJUnitRunner
}
```
