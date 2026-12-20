# Android TV 的 HEVC-FLV 复测

TV 默认使用 MediaCodec 处理 AVC/AAC FLV。调试版和发布版均可在「设置 → 播放与弹幕 → 播放器」选择 Rust FLV，处理[增强 hvc1 和旧式 CodecID 12](android-flv.md#hevc-两种输入)。HLS 仍交给 Media3。解码由 Android MediaCodec 执行。应用没有打包 FFmpeg 或 libx265。

## 授权范围

- 有合适的硬件候选时优先硬解。软件解码回退默认关闭。Android 10 及以上选中 Rust FLV 后，在「播放与弹幕」单独开启直播回退。退出 Activity 或切换播放器后清除同意状态。旧版偏好、外部 Intent 和直播票据均不能开启此选项。
- 仅允许 8 位、最高 720p、输入包速上限 30 帧/秒的受控回退。系统严重过热、热状态不可读或包速不合要求时拒绝或停止。Android 10 以下缺少可靠的硬件分类和温控接口，直播不开放此回退。
- 专项调试包可在「设置」末尾进入两个本地样本。样本固定走 Rust FLV，不改变直播后端。进入后右键打开「HEVC 样本 · Rust FLV」，选择「HEVC 软件解码回退 · 仅本地样本」。若已弹出失败控制栏，先按返回收起。确认框默认聚焦「取消」。按设备实际布局移动到「本次允许」。该授权仅限内置两份样本。旧系统可用这项例外验证系统提供的未分类解码器。
- [播放器验证](android-media-matrix.md#hevc-flv-设备复测)另覆盖软解被拒后切 AVC、解码器缺失、模拟硬解初始化失败、过热、两种格式的损坏配置及 Media3 回退限制。普通通用 Debug 和 Release 包均不附带这两份额外样本。

## 构建与安装

以下示例在仓库根 PowerShell 7 运行。使用独立 x86 TV 模拟器，先核实序列号。专项调试包和普通调试包共用 `com.xycz.simple_live_tv.debug`，会相互覆盖安装。不要在有个人数据的设备上运行。详见[环境准备](android-tv.md#本地构建)。

```powershell
& ./tools/prepare-windows.ps1
python -B -X utf8 tools/android-media-matrix.py --profiles 720p --hevc
$build = "$PWD/target/android/abi/x86"
& ./apps/android/gradlew.bat -p apps/android --project-cache-dir "$build/gradle-cache" `
  -PoptimizedRust=true -PseparateAbiOutput=true -Pabis=x86 -PtvHevcDemo=true -PmatrixProfile=720p-hevc `
  :app-tv:assembleDebug :app-tv:assembleDebugAndroidTest :core-player:assembleDebugAndroidTest
python -B -X utf8 tools/android-verify.py --app app-tv --variant debug --abis x86 --separate-abi-output --tv-hevc-demo
adb devices
$device = "emulator-5582"
adb -s $device install --no-streaming -r "$build/app-tv/outputs/apk/debug/app-tv-debug.apk"
adb -s $device install --no-streaming -r "$build/app-tv/outputs/apk/androidTest/debug/app-tv-debug-androidTest.apk"
adb -s $device install --no-streaming -r "$build/core-player/outputs/apk/androidTest/debug/core-player-debug-androidTest.apk"
adb -s $device shell am instrument -w -e class org.simplelive.player.HevcDeviceTest -e matrixProfile 720p-hevc org.simplelive.player.test/androidx.test.runner.AndroidJUnitRunner
$cases = "org.simplelive.tv.TvDemoFaultTest#enhancedHevcRemote,org.simplelive.tv.TvDemoFaultTest#legacyHevcRemote"
adb -s $device shell am instrument -w -e class $cases -e hevcDemo true com.xycz.simple_live_tv.debug.test/androidx.test.runner.AndroidJUnitRunner
```

单独启动普通本地目录可执行 `adb -s $device shell am start -S -n com.xycz.simple_live_tv.debug/org.simplelive.tv.MainActivity --es demo channels`，按菜单键进入设置。也可把 `channels` 改成 `hevc` 或 `hevc-legacy` 直接进入单个内置样本。外部参数不提供文件、媒体地址或授权。

## 2026-12-20 实测

[遥控测试](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvDemoFaultTest.kt)从本地频道目录进入，实际按方向键和确认键。先取消，检查尝试次数及授权状态均未改变。再选择允许，确认直播授权仍关闭，验证 1280×720 HEVC 输出、首帧回调和 PixelCopy 非单色像素。随后通过「故障测试」更换 Surface，检查旧 Surface 被销毁，原会话在新 Surface 恢复出画。

| TV 模拟器 | 首次未授权 | 允许样本后实际组件 | 增强 FLV 重建首帧回调 | 旧式 FLV 重建首帧回调 |
| --- | --- | --- | ---: | ---: |
| API 24 x86 | 无已确认的硬解，停止并提示 | OMX.google.hevc.decoder | 190 ms | 260 ms |
| API 34 x86 | 增强 FLV 直接出画，旧式 FLV 首次失败 | c2.goldfish.hevc.decoder | 647 ms | 1,006 ms |

每台通过 8 项播放器专项和 2 项遥控专项。API 34 的旧式样本在上一轮首次直接出画，本次初始失败的具体原因未记录。开放样本回退后，实际仍选中了系统标记为硬件的组件。重建时间从新播放尝试开始计算，仅为一次开发环境采样。模拟器使用的虚拟解码器、热状态及试验注入均不能证明真实盒子的硬解、功耗或持续帧率。Main10 仅有合成配置测试。未验证四站实际 HEVC 变体和真机热稳定性。

为核对首次失败，在测试包增加了失败阶段、原因、尝试序号和自动重试次数。保持同一应用 APK 再测两项遥控操作。API 24 两个样本在尝试 1 均报告 `VIDEO_OUTPUT / HEVC_UNAVAILABLE`，未自动重试，显式同意后出画。增强和旧式的 Surface 重建首帧分别为 197 和 233 毫秒。API 34 两个样本在未授权软件回退时均直接出画，分别为 582 和 821 毫秒。前一次旧式样本初始失败未复现，原因仍未确认。

更新网络等待和播放器释放逻辑后，两台 TV 再次各通过 8 项播放器和 2 项遥控检查。API 24 首次仍按策略停止，授权后增强、旧式样本重建首帧分别为 197 和 207 毫秒。API 34 两个样本首次均能出画，重建首帧分别为 591 和 935 毫秒。

加入跨页关注与播放器交接等待后的专项包 `95b8b2495083…` 在每台电视上通过 8 项播放器和 2 项遥控检查。API 24 仅在授权样本软解后出画，增强和旧式样本的重建首帧回调分别为 226 和 201 毫秒。API 34 两个样本首次均能直接出画，与其他模拟器并行测试时，增强和旧式样本的重建回调分别为 1,062 和 1,469 毫秒。仅保留 API 34 单独复测，仍分别用时 1,181 和 1,138 毫秒。两轮重建均超过 1 秒，不能仅归因于多台模拟器并行。重建回调用时与持有有效直播票据到首次出画的指标分开记录。

## 分开记录提交、渲染和回调

首帧排队调整前的专项包为 45,509,510 字节，SHA-256 为 `39e9d106f50ff99f1c18e26ff24eb39e239023c3e2b4ad0687951f7c76f66955`。两台模拟器上的 APK 摘要均与当时的文件一致，分别通过 8 项播放器和 2 项遥控测试。校验覆盖 APK 签名、16 KiB 对齐、ABI、许可、Core 接口 1 及两个样本的路径、长度与摘要。

[遥控测试](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvDemoFaultTest.kt)分三次观察同一会话。先以默认策略打开，再允许本地样本使用软件回退，最后替换 Surface。每个单元格依次为首次提交、解码器报告的渲染时间戳和应用收到回调的时间，单位为毫秒，起点为该次播放尝试。渲染时间戳无效时显示「未知」。实际屏幕发光时刻和物理硬解能力仍需在真机测量。

| API | FLV | 首次 | 允许回退后 | Surface 重建后 |
| --- | --- | --- | --- | --- |
| 24 | 增强 | 按策略停止 | 281 / 410 / 452 | 118 / 239 / 294 |
| 24 | 旧式 | 按策略停止 | 101 / 203 / 244 | 196 / 266 / 269 |
| 34 | 增强 | 1132 / 1185 / 1265 | 1193 / 1200 / 1308 | 1021 / 1078 / 1203 |
| 34 | 旧式 | 1113 / 1211 / 1279 | 1112 / 1116 / 1234 | 998 / 1128 / 1220 |

API 24 首次均报告 `VIDEO_OUTPUT/HEVC_UNAVAILABLE`，自动重试 0 次。手动允许后使用 `OMX.google.hevc.decoder`。API 34 测试时仅保留这一台模拟器，两个样本首次均选用 `c2.goldfish.hevc.decoder`。首次渲染时间为 1,185 和 1,211 毫秒，超过 1 秒参考值。重建后从开始尝试到首次提交分别为 1,021 和 998 毫秒，从提交到回调另需 182 和 222 毫秒。主要等待发生在首次提交之前，下节进一步拆分读流、解码器准备、等待解码输出和提交的时间。每种样本各运行一次，不能据此推断分位数或真实直播表现。

## 首帧排队对照

API 34 的首个可用视频帧经常比音频时钟早 21 毫秒。旧规则在超过 15 毫秒时保留解码输出，等下一次循环和音轨播放头推进。此时首帧已解码，但还没被交给 Surface。现在首个非空视频输出到达时，若已有 PCM，就启动音轨并在同一轮判断能否提交。音轨启动后允许首帧最多提前 25 毫秒排队，仍向 Surface 指定由音频时钟算出的未来呈现时间。后续帧保持 15 毫秒上限，迟到超过 90 毫秒仍丢弃。无音轨时沿用原来的单调时钟。

API 34 x86 TV 单机，解码器 `c2.goldfish.hevc.decoder`，RustFLV 低延迟档。测试从内置资产构造一次性票据，每轮运行旧式、增强两种 720p HEVC 样本，每种样本首次打开后暂停再恢复。五轮中第 1、3、5 轮先测旧策略，第 2、4 轮反过来。两包使用相同的采样代码，63 个资产与原生库文件逐项核对相同。对照版只在每轮视频泵送完成后检查音轨启动，所有视频帧的提前排队上限均为 15 毫秒。

| 时点或区间，毫秒 | 旧策略中位数 | 新策略中位数 | 旧策略 P95 | 新策略 P95 |
| --- | ---: | ---: | ---: | ---: |
| 首个压缩视频包送入解码器 | 163 | 157 | 274 | 281 |
| 解码器首次输出非空画面 | 706.5 | 724.5 | 900 | 817 |
| 从首次输出到首次提交的间隔 | 351 | 52 | 479 | 121 |
| 首次提交 | 1,075 | 763.5 | 1,251 | 932 |
| 首次渲染时间戳 | 1,085 | 812.5 | 1,269 | 1,004 |
| 首次渲染回调到达 | 1,215.5 | 1,060.5 | 1,389 | 1,131 |

| 样本与操作 | 旧策略渲染中位数，毫秒 | 新策略渲染中位数，毫秒 | 旧策略一秒内渲染 | 新策略一秒内渲染 |
| --- | ---: | ---: | ---: | ---: |
| 旧式首次起播 | 1,233 | 965 | 0 / 5 | 3 / 5 |
| 旧式暂停恢复 | 1,092 | 726 | 0 / 5 | 5 / 5 |
| 增强首次起播 | 1,078 | 810 | 2 / 5 | 5 / 5 |
| 增强暂停恢复 | 1,036 | 787 | 1 / 5 | 5 / 5 |

每组 20 次，共用一份固定次序的设备测试，旧式样本首先执行，格式与进程预热因素无法分离。按最近秩法取 P95。两组观察窗口内均无主动迟到丢帧。首次调度时旧组 18 次、新组 17 次已有音频时钟，偏差中位数均为 21 毫秒，其余留空。新组 18 次在一秒内渲染，旧式首次起播仍有两次分别用时 1,004 和 1,013 毫秒。渲染时间戳是平台代理指标，这组数据不足以确认一秒目标、物理音画同步或真实直播性能。

### 复测当前调度

用上文的 x86 专项构建并安装播放器仪器包。每次运行以下两项测试可获得四份计时记录。使用 PowerShell 7，保留每轮的独立原始文件。要做对照，使用保留相同计时点的两份仪器包，交替安装，分别向[汇总脚本](../benchmarks/android/hevc_startup.py)传每一组的文件。

```powershell
$case = 'org.simplelive.player.HevcDeviceTest'
$tests = "$case#enhancedVideoPlaysAndResumes,$case#legacyCodec12PlaysAndResumes"
$runner = 'org.simplelive.player.test/androidx.test.runner.AndroidJUnitRunner'
$logs = foreach ($n in 1..5) {
    $log = "target/android/hevc-start-$device-$n.log"
    adb -s $device shell am instrument -w -e class $tests -e matrixProfile 720p-hevc $runner > $log
    if ($LASTEXITCODE) { throw "无法运行第 $n 轮" }
    $log
}
python -B -X utf8 benchmarks/android/hevc_startup.py $logs
if ($LASTEXITCODE) { throw "无法核对 HEVC 计时" }
```

`SLHEVC` 行中 `gate` 为缓冲门槛放行时刻，`audio` 依次为音频解码器启动、首次写入 PCM 和启动音轨。视频时点 `video` 依次为打开输入、首包、关键帧、开始准备视频、请求创建解码器、创建完成、配置完成、启动完成、首包送入、首个非空输出、提交调用前、提交返回和收到渲染回调。时间均相对于本次尝试起点。渲染时间戳另列在 `render`，无效值保持为空。脚本核对四条记录、阶段顺序、输出进度、丢帧计数和 JUnit 结果，分别报告起播、恢复和合计，不会用回调时间填补未知的渲染时刻。

## 调整后专项包复测

用于下表时序测量的上一版专项包 `target/android/Simple-Live-TV-HEVC-x86-debug.apk` 为 45,512,710 字节，SHA-256 为 `5771d04349aaa62f65eb58fab12e9cc4cafb8242e6295ed6c7076cc73d3c3a02`。两台模拟器上的 APK 摘要均与该文件一致，分别通过 8 项播放器和 2 项遥控测试。校验覆盖 APK 签名、16 KiB 对齐、ABI、许可、Core 接口 1 及两个样本的路径、长度与摘要。

下表沿用「提交 / 渲染时间戳 / 回调」的顺序，单位为毫秒。API 24 默认策略阻止未验证的软件解码器，手动允许本地样本后再试。API 34 两种样本均使用模拟器的 HEVC 解码器。

| API | FLV | 首次 | 允许回退后 | Surface 重建后 |
| --- | --- | --- | --- | --- |
| 24 | 增强 | 按策略停止 | 122 / 212 / 272 | 105 / 192 / 257 |
| 24 | 旧式 | 按策略停止 | 153 / 300 / 359 | 99 / 185 / 207 |
| 34 | 增强 | 863 / 997 / 1200 | 937 / 995 / 1160 | 891 / 952 / 1178 |
| 34 | 旧式 | 1228 / 1312 / 1395 | 958 / 972 / 1328 | 805 / 874 / 1145 |

在 API 34 只保留这一台模拟器，另跑五轮起播与恢复，每轮 4 次。20 次解码器渲染时间中位数为 980 毫秒，P95 为 1,393 毫秒，13 次在 1 秒以内。渲染回调到达应用的 P95 为 1,527 毫秒，解码器首次输出非空画面的 P95 为 1,058 毫秒。解码器输出至提交的等待中位数为 59.5 毫秒。视频主动丢帧 0 次。其中十次恢复均在 1 秒内渲染。五次增强 FLV 首次起播有三次在 1 秒内，渲染中位数 994 毫秒。旧式 FLV 五次首次起播均超过 1 秒，渲染中位数 1,133 毫秒。首帧目标仍未达标。本轮在多组仪器与转译测试结束后运行，未穿插旧策略，不能把差异归因于单一改动。此轮结果与上面的交错对照分别报告。真机功率和物理音画同步尚未测量。

## 独立进程起播与恢复

同一条仪器命令中运行两个样本时，第二项会复用已经初始化的应用进程。为排除这一点，可将每个样本放在独立的一次仪器运行中。每轮交替先后顺序，每个进程内仍由同一个播放会话完成起播和恢复。此测试保留系统媒体服务与文件缓存，不能视为整机冷启动。时间从播放尝试开始计算，包含样本读取与解码，不含进程启动、房间解析与拿到播放凭证所需的时间。

先按本文的步骤安装播放器专项测试包。只保留一台测试设备，避免同时运行构建和其他媒体任务。以下 PowerShell 命令生成 20 份独立日志。

```powershell
$case = 'org.simplelive.player.HevcDeviceTest'
$runner = 'org.simplelive.player.test/androidx.test.runner.AndroidJUnitRunner'
$methods = @('enhancedVideoPlaysAndResumes', 'legacyCodec12PlaysAndResumes')
$logs = foreach ($i in 1..10) {
    foreach ($test in @($methods[$i % 2], $methods[($i + 1) % 2])) {
        $log = "target/android/hevc-isolated-$device-$i-$test.log"
        if (Test-Path -LiteralPath $log) { throw "请保留上一轮日志，换用新的文件名前缀" }
        adb -s $device shell am instrument -w -e class "$case#$test" -e matrixProfile 720p-hevc $runner > $log
        if ($LASTEXITCODE) { throw "仪器执行失败" }
        Start-Sleep -Milliseconds 600
        $log
    }
}
python -B -X utf8 benchmarks/android/hevc_startup.py --isolated @logs
if ($LASTEXITCODE) { throw "单样本结果不完整" }
```

`--isolated` 要求相邻两份日志各通过一个不同的样本，且每份都包含首次起播和暂停恢复。缺项、路径重复、混用双样本日志时会停止汇总。默认模式仍核对同一份日志中的两个样本。新增的 `operations.open` 与 `operations.resume` 分别汇总两个样本的首次起播和恢复。`create_to_start` 包括创建、配置和启动解码器，`created_to_start` 从创建完成开始计算，`input_to_output` 是首个视频包入队到应用读出首个非空视频输出的间隔，包含应用调度时间。

### 独立进程实测

2026-12-20 在 Windows 上只保留 API 34 x86 的 SimpleLiveTV 模拟器。沿用本轮已经运行过多组测试的模拟器，不重启系统。未并行构建。播放器专项测试 APK 的 SHA-256 为 `b33d9813c4e8bf2e2f551c3aa25767290c406bda0c1e56c464c714d3442d3707`。每种样本独立运行 10 次，每次执行起播和暂停恢复各一次。20 份仪器日志全部通过，播放器报告的视频主动丢帧为 0。原始日志与报告在本机 `target/android/v16-iso-*.log` 和 `target/android/v16-iso.json`。

表中各阶段均为中位数 / P95，单位毫秒。末列根据解码器渲染时间戳统计。P95 使用最近秩法，分别在各组原始样本上计算。

| 操作 | 送入首包 | 首包至输出 | 首个输出 | 首帧渲染 | 回调到达 | 1 秒内渲染 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 首次起播 | 242.5 / 308 | 836.5 / 947 | 1,062 / 1,207 | 1,233.5 / 1,650 | 1,597 / 1,775 | 1 / 20 |
| 暂停恢复 | 225.5 / 247 | 709 / 807 | 891 / 1,016 | 1,061.5 / 1,456 | 1,416.5 / 1,584 | 3 / 20 |
| 合计 | 225.5 / 292 | 766 / 943 | 980.5 / 1,188 | 1,195 / 1,483 | 1,470 / 1,685 | 4 / 40 |

旧式和增强样本的首次渲染中位数分别为 1,227 和 1,237 毫秒。首次出画未达到 1 秒参考值。首次起播时应用读到首个非空视频输出的中位数已超过 1 秒，首个输出到提交的等待中位数为 77 毫秒。后续需要区分送入压缩包、驱动解码、输出读取和系统合成的等待。该模拟器报告的 `c2.goldfish.hevc.decoder` 不能代表真实芯片。此前的同进程样本、调度负载和测试顺序不同，不能用两组绝对值判断回归原因。

独立进程基线对应的 TV 遥控专项包 `Simple-Live-TV-HEVC-x86-debug.apk` 为 45,589,254 字节，SHA-256 为 `3f2b50cf994f19400402e31a5e3b471ce42440ba54e0cc2eb666b3ad26781fc1`。两台电视均通过 2 项遥控操作和 8 项播放器专项测试。API 24 在确认允许本地样本回退后，增强和旧式样本首次渲染分别用时 180 和 234 毫秒。API 34 的两种样本首次渲染分别为 1,475 和 1,357 毫秒。遥控用例与上表的播放器测试使用不同入口。复测后两台电视均恢复通用包，并通过 4 项电视操作与 2 项播放器交接回归。

## 首帧前的解码输出调度

2026-12-20 在同一台已启动的 SimpleLiveTV（API 34 x86）上交错安装播放器仪器包。每轮使用相同顺序测两种 720p HEVC-FLV，下一轮同时交换样本和包的先后顺序。每次安装后核对设备上的 APK 摘要。每个样本单独启动仪器进程，执行一次起播与暂停恢复。没有并行构建或运行其他模拟器。每条记录都核对 30 帧以上提交、Surface 非单色画面、音视频格式及尝试序号。对照包沿用上节的原生库，计时不含网络和进房。

第一组对照在首帧前每送两份视频压缩包检查一次输出。遇到格式变化时立刻再做一次非阻塞读取。音频时钟、预缓冲、解码器选择、丢帧阈值和软解限制保持原样。基线为 `b33d9813c4e8…`，第一次调整为 `8bf1e02640b7…`，原始记录位于本机 `target/android/v17-a-{before,after}-*.log`。两组各执行 10 轮。下表用中位数 / P95 表示毫秒数。

| 策略 | 操作 | 首包至首个输出 | 首次提交前的调度等待 | 首帧渲染 | 回调到达 | 1 秒内渲染 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 基线 | 首次起播 | 852 / 987 | 82 / 158 | 1,259.5 / 1,716 | 1,574.5 / 1,824 | 0 / 20 |
| 首帧前交错取帧 | 首次起播 | 293.5 / 413 | 2 / 5 | 608 / 1,297 | 983 / 1,663 | 17 / 20 |
| 基线 | 暂停恢复 | 693.5 / 815 | 77.5 / 167 | 1,052.5 / 1,436 | 1,395.5 / 1,549 | 7 / 20 |
| 首帧前交错取帧 | 暂停恢复 | 255.5 / 356 | 3 / 5 | 490.5 / 1,108 | 961.5 / 1,282 | 17 / 20 |

按轮次和样本配对，起播 18 次更快，渲染耗时差值中位数为 −642.5 毫秒。恢复 17 次更快，差值中位数为 −549.5 毫秒。两组各有 38 次能在首个输出处读取音频时钟，偏差中位数都是 21 毫秒。两组首帧提交前均无主动丢帧，但提交后出现丢帧的尝试从 1 次变为 8 次，主动丢帧合计从 1 帧变为 9 帧。观察窗口内分别提交 2,005 和 1,905 帧。各次观察时长不同，不以这些数值推算稳态丢帧率。

### 首次回调前的送包上限

随后比较两种上限。新策略在取到首个非空输出前，先检查是否已有画面。没有就继续送包，不等单个输入必须产出画面。收到首个渲染回调后，每轮恢复最多四份输入。音频仍允许每轮处理四份输入。

| 同轮对照 | 每组起播及恢复 | 渲染中位数 / P95，毫秒 | 1 秒内 | 出现主动丢帧的尝试 | 主动丢帧 / 提交帧数 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 第二组，首帧前交错取帧 | 16 | 570.5 / 1,038 | 15 | 3 | 3 / 796 |
| 第二组，回调前最多两包 | 16 | 493.5 / 838 | 16 | 1 | 1 / 644 |
| 第三组，基线 | 40 | 1,267 / 1,687 | 5 | 1 | 3 / 1,989 |
| 第三组，回调前最多一包 | 40 | 417.5 / 503 | 40 | 8 | 11 / 1,746 |

第二组有 4 轮，第三组有 10 轮。各自独立交错运行。原始记录为 `target/android/v17-b-{after,bounded}-*.log` 与 `target/android/v17-c-{before,single}-*.log`。两包仪器包摘要前缀为 `ca5b81cfc696`，一包为 `7ff44f0373d0`。全部首次提交前主动丢帧均为 0。一包方案的起播、恢复渲染 P95 分别为 549、496 毫秒，但一次恢复在短观察窗口内丢了 4 帧。两种上限没有在同一轮中直接对照，不能据此认定哪一种丢帧更少。

### 复核成对日志

同一次对照中，两组的日志按相同轮号排序。每轮两份文件可以交换顺序。先使用上文的 `--isolated` 汇总各组，再按轮次、格式和操作比对渲染耗时。下面复核第一组，缺少任意一侧的时间戳时不计算配对差。汇总中 `ms.render.n` 是有效渲染记录数，`submitted_frames` 是累计提交数，`attempts_with_drops` 是至少丢过一帧的尝试次数。

```powershell
@'
from pathlib import Path
import sys
sys.path.insert(0, "benchmarks/android")
from hevc_startup import load_runs, paired_render_deltas

def rounds(variant):
    paths = []
    for n in range(1, 11):
        pair = sorted(Path("target/android").glob(f"v17-a-{variant}-{n}-*.log"))
        if len(pair) != 2:
            raise ValueError("每轮必须恰好两份单样本日志")
        paths.extend(pair)
    return load_runs(paths, isolated=True)

print(paired_render_deltas(rounds("before"), rounds("after")))
'@ | python -B -X utf8 -
```

### 两包上限与迟到追帧

第四组保留首次渲染回调前每轮最多送两包的策略。已出现超过 90 毫秒的迟到丢帧时，提前恢复正常的四包上限，避免在追帧时仍限制输入。没有改变按音频时钟调度、首个有效画面最多提前 25 毫秒提交、后续最多提前 15 毫秒提交的规则。已经取出但还没到提交时间的画面保留到下一次调度。

2026-12-20，API 34 x86，单台模拟器，未同时构建。基线为 `b33d9813c4e8…`，本次候选播放器仪器包为 `0b7ecdd14a1d…`，均早于[听直播排队回调修复](android-player.md#听直播后恢复画面的首帧检查)。每轮交替安装顺序，同一轮两组使用相同样本顺序。两组分别 20 次独立进程起播和 20 次暂停恢复。共 80 次都报告 `c2.goldfish.hevc.decoder`。对照包与候选包中的 63 个资产和原生库文件中只有 `libsimple_live_ffi.so` 不同，包含同期共享库改动，不能把全部差异归因于 Kotlin 调度。

| 版本 | 操作 | 首包至首个输出 | 首次提交前的调度等待 | 首帧渲染 | 回调到达 | 1 秒内渲染 | 主动丢帧 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 基线 | 起播 | 966 / 1,203 | 98.5 / 208 | 1,407.5 / 1,988 | 1,818.5 / 2,104 | 0 / 20 | 0 |
| 候选 | 起播 | 252 / 357 | 3 / 3 | 589 / 760 | 818 / 1,059 | 19 / 20 | 1 |
| 基线 | 恢复 | 827.5 / 1,036 | 74.5 / 100 | 1,157 / 1,335 | 1,590.5 / 1,768 | 0 / 20 | 1 |
| 候选 | 恢复 | 222.5 / 342 | 3 / 3 | 487 / 647 | 711.5 / 808 | 20 / 20 | 12 |

表中时间为中位数 / P95，单位毫秒。候选的 40 次配对渲染时间均较短，起播、恢复差值中位数分别为 −769.5 和 −675.5 毫秒。唯一超过 1 秒的候选渲染记录是旧式 FLV 首次起播，1,099 毫秒。两组各 39 次能在首个视频输出时获得音频时钟，调度差中位数均为 21 毫秒。

两组首次提交前均无主动丢帧。在其后的短观察期，基线提交 1,913 帧，1 次尝试丢弃 1 帧。候选提交 2,081 帧，8 次尝试合计丢弃 13 帧，其中暂停恢复占 12 帧。各次观察时长不同。候选的起播渲染 P95 在 1 秒内，但回调 P95 仍为 1,059 毫秒，且恢复后丢帧增加。该轮测试保留了当时的 Media3 默认设置，Rust FLV 仍为可选路径。没有测量实体屏幕呈现或硬件能耗。

本机留存 `target/android/v17-d-{before,final}-*.log`、各轮安装包摘要及 `v17-d-{before,final}-aggregate.json`。复核时把上一节示例的 `v17-a-` 换为 `v17-d-`，对比 `before` 和 `final`。

### 电视遥控器与画面重建复测

2026-12-20，x86 专项调试包 `96667c755ff4…`，在两台电视模拟器上各运行增强和旧式 720p FLV 一次。三列分别对应首次尝试、用遥控器允许测试样本回退后的再次尝试和重建 Surface 后的第三次尝试。每格依次为首次提交、首帧渲染、回调的毫秒数，均从本次尝试开始计算。

| 模拟器与样本 | 首次尝试 | 允许样本回退 | 重建 Surface |
| --- | ---: | ---: | ---: |
| API 24 增强 | 解码器不可用 | 73 / 165 / 317 | 68 / 149 / 160 |
| API 24 旧式 | 解码器不可用 | 158 / 263 / 316 | 64 / 159 / 167 |
| API 34 增强 | 472 / 487 / 684 | 587 / 601 / 858 | 515 / 527 / 944 |
| API 34 旧式 | 715 / 725 / 865 | 456 / 563 / 742 | 495 / 504 / 754 |

API 24 首次均报告 `VIDEO_OUTPUT/HEVC_UNAVAILABLE`，没有自动重试。手动允许样本回退后才使用 `OMX.google.hevc.decoder`。API 34 首次就能出画，记录的解码器为 `c2.goldfish.hevc.decoder`。这组检查验证遥控器触发的状态转换，单次时长不用于比较设备表现或认定物理硬解。日志在本机 `target/android/v18-remote-emulator-*.log`。
