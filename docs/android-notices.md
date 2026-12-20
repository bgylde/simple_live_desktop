# Android TV 与手机第三方声明

本地 APK 的 `assets/licenses/` 包含项目的 [GPL-3.0 许可](../LICENSE)、[第三方声明及 AllLive 原文](../THIRD_PARTY_NOTICES.md)、Rust 与 Gradle 的依赖索引及许可正文。先读 `review.json`，再从 `rust/index.json` 或 `gradle/index.json` 的 `files` 字段定位正文。文件路径相对于各自索引，`texts/` 下的文件名采用原文的 SHA-256，重复正文在同一索引内只存一份。

Android 6 上，JNA 需要 `Map.computeIfAbsent` 等回移实现。应用和共享库的独立测试包都启用核心库脱糖。L8 单独处理 `desugar_jdk_libs`，因此构建时还将对应 JAR 加入两端的依赖索引，并核对 Google Maven 的 POM、JAR 和 [GPL-2.0 附 Classpath 例外的上游正文](../tools/package/notices/upstream/desugar_jdk_libs/LICENSE.txt)。

## 本地正式签名

Android 的手机和 TV 应用分别使用独立的签名密钥。未配置 `apps/android/signing/` 时，`assembleRelease` 生成未签名包。配置此目录后，Gradle 从 `release.properties` 读取 `app-mobile` 和 `app-tv` 各自的 `.storeFile` 和 `.keyAlias`。密钥库路径相对于签名目录。Debug 和旧版迁移测试仍使用各自的调试签名。

本地配置文件使用 UTF-8，`storePassword` 为共享口令。可用 `<模块名>.storePassword` 单独设置密钥库口令，`<模块名>.keyPassword` 默认使用对应密钥库的口令。文件含明文凭据，整个签名目录已被 Git 忽略。请限制访问权限，并在仓库外安全备份。正式构建建议使用 `--no-daemon --no-configuration-cache`。

## 复现与核对

在仓库根目录操作。使用项目锁定的 Rust 工具链、Python 3.11 以上和已缓存的 Gradle、Cargo 依赖。Rust 标准库的声明来自当前工具链的 `rust-docs` 组件。缺失时本地 Android 构建会列出待补项，执行 `rustup component add rust-docs` 后需重新生成。桌面打包仍要求该组件。

```powershell
& ./tools/prepare-windows.ps1
& ./apps/android/gradlew.bat -p apps/android --offline -Pabis=x86 :app-tv:generateDebugNotices
Get-Content target/android/build/app-tv/generated/notices/debug/licenses/review.json
```

正常组装 APK 时也会执行对应变体的生成任务。`collectDebugArtifacts` 把 `debugRuntimeClasspath` 上的外部 AAR 和 JAR 导出到 `target/android/build/app-tv/generated/debug.tsv`。每行依次是 group、module、version 和制品绝对路径，使用 UTF-8 和制表符。TSV 仅留在构建目录。已导出 TSV 后，可单独离线运行收集脚本。

```powershell
python -X utf8 tools/android-notices.py --artifacts target/android/build/app-tv/generated/debug.tsv --abis x86 --out target/android/notices-check/assets
```

使用其他 ABI 时，同步更新 Gradle 的 `-Pabis` 与脚本的 `--abis`。例如 `arm64-v8a,armeabi-v7a,x86,x86_64`。生成目录限定在仓库 `target/` 下。脚本只替换带本工具版本标识的 `licenses/`，不接触其他资产。安装 `rust-docs`、更新工具链或调整本地依赖缓存后可给 Gradle 加 `--rerun-tasks`。

组装对应 APK 后，使用[本地校验工具](../tools/android-verify.py)检查桌面入口、签名、16 KiB 对齐、64 位 ELF 装载段、ABI、许可与演示资产。调试包与已签名的 Release 包均执行验签。带 `-unsigned.apk` 后缀的 Release 只核对结构和内容。单架构包额外指定 `--abis`。

工具使用 Build Tools 36.0.0 的 `aapt2 dump badging` 读取最终 APK，报告的 `manifest` 字段列出应用标识、版本、可调试标记、SDK 和启动 Activity。TV 的 `LAUNCHER` 和 `LEANBACK_LAUNCHER` 入口各一项，均指向同一主界面。TV 包须声明横幅，并将 Leanback 和触摸屏标记为可选。手机应只有普通启动入口，且不能强制要求 Leanback。两端同时核对图标、名称、ABI 和目标 API 36。TV 最低 API 23，手机最低 API 24。普通 Debug 使用 `.debug` 后缀，同包名覆盖安装另按[专用升级流程](android-tv-upgrade.md)核对。

原先七个 APK 的清单按当时的入口规则通过，版本名为 `0.1.0`、版本号为 1。该检查只能核对当前开发包的版本字段是否有效。正式发版还需确认版本递增、签名和真机桌面展示。

```powershell
$bridge = "target/android/build/core-bridge/outputs/apk/androidTest/debug/core-bridge-debug-androidTest.apk"
foreach ($app in "app-tv", "app-mobile") {
    foreach ($variant in "debug", "release") {
        python -X utf8 tools/android-verify.py --app $app --variant $variant --require-build-info --bridge-apk $bridge
        if ($LASTEXITCODE -ne 0) { throw "检查失败 $app $variant" }
    }
}
```

生成 Kotlin 绑定时，[构建脚本](../tools/android-native.py)从同批编译的绑定生成器读取 [Core 接口号](../crates/simple_live_ffi/src/lib.rs)，将其与仓库 HEAD、工作树是否含本地改动和根锁文件的 SHA-256 写入 `assets/simple-live-build.json`。记录只含版本字段和摘要，省略机器名、本地路径、分支、文件列表及时间。若生成绑定前后的提交、工作树状态或锁文件摘要不同，构建会停止。没有 Git 信息的源码归档将两个 Git 字段置空。

`provenance.apk` 取自包内，`provenance.verification` 单列核对时的本地状态。校验工具拒绝重复字段、错误类型、未知格式、与随包锁文件不一致的摘要以及与可识别 AGP 版本冲突的记录。`--require-build-info` 额外要求接口号存在、Git 提交和锁文件与当前工作区相符。离线审计历史包或无 Git 的源码包时可去掉此选项，缺失的信息保留为空。工作树有改动时，HEAD 仅标识开发基线，无法据此复原本地改动。分发时还需单独复核源码与签名。

使用 `--bridge-apk` 前，以相同的 Rust 构建选项运行 `:core-bridge:assembleDebugAndroidTest`。上面的 Debug 和 Release 对照均使用 `-PoptimizedRust=true`。该选项逐字节核对构建记录，并验证每个目标 ABI 的 Rust 动态库与桥接测试包的 SHA-256 相同。测试包可额外包含其他 ABI。报告在 `provenance.bridge_test` 下列出仪器包和各 Rust 库的摘要。未构建仪器包或专门比较不同优化级别时可省略该参数，此时没有跨包一致性证据。

Core 接口从 1 开始，导入预览新增分类计数、待确认序号和写入判定后升至 2。后续业务契约发生不兼容变化时递增，独立于 `simple_live_ffi` 1.0.2 和 UniFFI 0.30.0。应同时更新 Android、Apple 和 HarmonyOS 端的契约测试并重建各端绑定与原生库。Android 的 [BridgeContractTest](../apps/android/core-bridge/src/androidTest/java/org/simplelive/bridge/BridgeContractTest.kt) 还会核对随包版本和运行时实际加载的 Rust 库。离线测试可运行 `python -B tools/test_android_verify.py`。

较早核对的七个 APK（四个通用包、两个 ARM64 单架构包和 x86 HEVC 调试包）均匹配 `Cargo.lock`，SHA-256 为 `25dcdcb69e55d26e4dd40c6102198d39afeca3c1088505d87d8ac444e52d0987`，当时尚无随包构建记录。更新后的四个通用包、两个 ARM64 单架构包和 x86 HEVC 调试包均已通过 `--require-build-info` 检查，均记录开发基线 `e7644f6f3ed234f23bdd7bf23544dcf0170ae3ea`、`git_dirty=true`、Core 接口 2 和锁文件摘要 `a27443ff02b8c31d3980d407776b90ee5f99903e4e7dedbae136c2cb7d4b5f02`。七个 APK 的对应 ABI 均通过 `--bridge-apk` 校验，桥接测试 APK 的 SHA-256 为 `4464cbaf172ca316f30e1d218c1bf7f929c93a9faae4c9c488ca0571808d3b53`。

也可逐文件比对许可资产，变体或输出目录改变时相应调整路径。

```powershell
@'
from pathlib import Path
from zipfile import ZipFile
base = Path("target/android/build/app-tv")
root = base / "generated/notices/debug"
expected = {"assets/" + f.relative_to(root).as_posix(): f.read_bytes()
            for f in root.rglob("*") if f.is_file()}
with ZipFile(base / "outputs/apk/debug/app-tv-debug.apk") as apk:
    items = [i for i in apk.infolist() if i.filename.startswith("assets/licenses/")]
    assert expected and len(items) == len(expected)
    assert {i.filename: apk.read(i) for i in items} == expected
    print(len(items), sum(i.compress_size for i in items))
'@ | python -
```

## 收集范围

- [Rust 收集器](../tools/package/notices.py) 对每个 Android target 以 `simple_live_ffi` 为根运行离线、锁定的 `cargo metadata` 和 `cargo tree`，合并普通运行依赖，排除工作区成员、测试、构建依赖和宿主机过程宏。多 ABI 时 `targets` 字段保留各包适用的目标。附上 `Cargo.lock`、编译器版本和标准库材料。该集合可能包含被链接器剔除的代码。
- [补充清单](../tools/package/notices/manifest.json) 按精确版本、仓库提交、Cargo 原始清单和正文散列补齐许可。`uniffi`、`uniffi_core`、`uniffi_pipeline` 0.30.0 共享[该提交的 MPL-2.0 原文](https://github.com/mozilla/uniffi-rs/blob/47cb43774d7d4dc2fb13225fb95fb1eb24efa893/LICENSE)。Rust 侧还包括 `qrcode` 0.14.1（MIT 或 Apache-2.0）、`rusqlite` 0.44.0 与 `libsqlite3-sys` 0.41.0（MIT）。后两者的许可字段描述 Rust 包。
- [Android 收集器](../tools/android-notices.py) 读取实际制品和[已核对的 POM 摘要](../tools/package/notices/android.json)。同一路径重复行只计一次。它保留 AAR、JAR 以及 AAR 内 `classes.jar` 和 `libs/*.jar` 中的 LICENSE、NOTICE、COPYING 和 COPYRIGHT，按已核对的声明补入现有 SPDX 正文。JNA 选用 Apache-2.0，另保留其双许可声明和 [libffi 原文](https://github.com/java-native-access/jna/blob/5.17.0/native/libffi/LICENSE)。保留 OkHttp 的 Public Suffix List NOTICE 并附 MPL-2.0 原文。
- 脚本不下载材料。新增坐标会列入 `gradle/review.json`，不会按 group 推测许可。已核对坐标的制品散列变化、补充正文散列不符或同一坐标出现多件不同制品会中止生成。替换依赖时，按实际坐标从 [Google Maven](https://dl.google.com/dl/android/maven2/) 或 [Maven Central](https://repo.maven.apache.org/maven2/) 核对 POM 与压缩包。检查 POM 的 licenses 和父 POM，例如 Guava 的声明来自 guava-parent。将原始 POM、制品及适用父 POM 的 SHA-256、许可表达式写入摘要，再复核嵌入声明和原生代码。新增许可或例外需同步补正文和来源。

## Android TV 本地测量

在 Windows 上按当前 debug 运行依赖复测，四个 ABI 的 Rust 外部包并集为 140 项，Gradle 制品为 54 项。各索引均有许可声明和正文。下表给出该变体的主要依赖与压缩制品字节数，供依赖调整时比较。Gradle 输入共 15,319,050 字节，包含供多个 ABI 使用的库及不会进入应用的元数据。编译、合并、裁剪和对齐会改变最终 APK 大小。

| 组件 | 用途 | 所选许可 | AAR/JAR 合计字节 |
| --- | --- | --- | ---: |
| AndroidX Media3 1.6.1 | 播放、解封装与 HLS | Apache-2.0 | 3,258,409 |
| AndroidX Activity 1.10.1 与 RecyclerView 1.4.0 | 系统页面和遥控列表 | Apache-2.0 | 684,494 |
| 其他 AndroidX，含 annotation-jvm 1.9.1 | 生命周期、兼容层及注解 | Apache-2.0 | 2,982,599 |
| Guava 33.3.1-android 及辅助包 | Media3 的集合与并发依赖 | Apache-2.0 | 2,925,009 |
| Kotlin stdlib 2.2.10、兼容包、协程 1.8.1、JetBrains 注解 23.0.0 | Kotlin 运行时和异步任务 | Apache-2.0 | 3,349,133 |
| OkHttp 4.12.0 与 Okio 3.9.0 | 图片网络传输与斗鱼弹幕 WSS | Apache-2.0，域名后缀表另附 MPL-2.0 | 1,161,620 |
| Coil 2.7.0 | 图片加载和缓存 | Apache-2.0 | 435,537 |
| JNA 5.17.0 | Kotlin 调用 Rust 动态库 | Apache-2.0，另附 libffi 声明 | 522,249 |

TV 通用构建的 debug 与未签名 release 各含 150 份许可文件，解压后共 2,437,613 字节。逐字节比对 APK、对应 Gradle 生成目录和仓库总声明。表中各项均为字节，压缩负载取 ZIP 的 `compress_size`，不含目录及对齐开销。APK 大小使用重新打包后的文件测量，增量打包可能保留较大的填充空间。

| 变体 | APK 总大小 | 许可压缩负载 | 合成媒体压缩负载 |
| --- | ---: | ---: | ---: |
| debug | 53,491,441 | 515,841 | 4,103,391 |
| release，未签名 | 47,438,637 | 347,114 | 0 |

每个 ABI 的原生库均为 `libsimple_live_ffi.so` 和 `libjnidispatch.so`。前者包含共享业务、传输与生成的桥接接口，大小无法分摊到单个 Rust 依赖。

| ABI | Rust 动态库字节 | JNA 动态库字节 |
| --- | ---: | ---: |
| arm64-v8a | 10,577,184 | 165,992 |
| armeabi-v7a | 7,460,724 | 116,344 |
| x86 | 11,716,424 | 116,260 |
| x86_64 | 11,378,176 | 116,904 |

## Android 手机本地测量

手机端使用相同的收集脚本。将前文命令中的 `app-tv` 换为 `app-mobile`，并按实际构建选择 ABI。脚本直接复测时使用独立输出目录，避免覆盖 TV 结果。

```powershell
python -X utf8 tools/android-notices.py --artifacts target/android/build/app-mobile/generated/debug.tsv --abis x86 --out target/android/notices-check/mobile-assets
```

本次手机 debug 输入中有 79 份 AAR/JAR，四个 ABI 共有 140 个 Rust 外部包。制品与许可正文的散列均已核对。相对 TV 额外核对了 40 个坐标或版本，均声明 Apache-2.0。手机端输入合计 43,001,628 字节，其中 `androidx.compose.*` 为 26,566,277 字节。该统计为编译前压缩包大小。

四架构手机包每个变体均附带 150 份许可文件，解压后共 2,461,762 字节。

| 变体 | APK 总大小 | 许可压缩负载 | 合成媒体压缩负载 |
| --- | ---: | ---: | ---: |
| debug | 60,168,448 | 519,223 | 4,103,391 |
| release，未签名 | 52,296,528 | 349,989 | 0 |

| 主要新增依赖 | 用途 |
| --- | --- |
| Activity Compose 1.10.1 与 Compose UI、Foundation、Runtime、Animation 1.8.3 | 页面、布局、状态及动效 |
| Material 3 1.3.2、Material Icons Core 1.7.8、Material Ripple 1.7.0 | 控件、图标和点击反馈 |
| Coil Compose 2.7.0 与 Accompanist Drawable Painter 0.32.0 | 加载图片和绘制 Drawable |
| Lifecycle 2.8.7、Collection 1.5.0、JSpecify 1.0.0 | 生命周期、集合及空值注解 |
| AndroidX Graphics Path 1.0.1 | 路径图形操作，AAR 含四个 ABI 的 `libandroidx.graphics.path.so` |

## 单架构体积抽测

为避免覆盖已校验的通用 APK 与各自的声明，使用 `-PseparateAbiOutput=true` 并指定一个 ABI，同时用 `--project-cache-dir` 把任务执行历史放在该架构目录下。构建结果放在 `target/android/abi/<ABI>/`。以下在 Windows 仓库根目录运行。最新未签名 ARM64 Release 中，TV 为 16,457,385 字节（15.69 MiB），手机为 21,265,863 字节（20.28 MiB）。按 20 MiB 参考值计算，TV 低 4,514,135 字节，手机高 294,343 字节。两包均通过结构与随包内容检查。下方安装占用来自较早的测试签名版本。

```powershell
& ./tools/prepare-windows.ps1
& ./apps/android/gradlew.bat -p apps/android --project-cache-dir "$PWD/target/android/abi/arm64-v8a/gradle-cache" -PseparateAbiOutput=true -Pabis=arm64-v8a -PoptimizedRust=true :app-tv:assembleRelease :app-mobile:assembleRelease
python -B tools/android-verify.py --app app-tv --variant release --abis arm64-v8a --separate-abi-output
python -B tools/android-verify.py --app app-mobile --variant release --abis arm64-v8a --separate-abi-output
```

### ARM64 安装测量

2026-12-20 在新建的 API 33 x86_64 模拟器上用 ARM64 转译测量。两个单架构 Release 均通过 16 KiB 对齐、许可、原生库和调试样本排除检查。只在本地副本上用临时测试密钥签名，再用 `apksigner verify` 和 `zipalign -c -P 16 4` 复核。没有使用发行凭据。模拟器此前没有这两个包，测量时应用均未启动。

| 应用 | 未签名 APK 字节 | 签名 APK 字节 | 估算压缩下载字节 | 安装后 base.apk 分配 KiB | 系统 appBytes | 系统 dataBytes | 其中 cacheBytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| TV | 16,329,098 | 16,372,627 | 10,231,023 | 15,996 | 29,806,592 | 53,248 | 32,768 |
| 手机 | 21,137,580 | 21,179,585 | 14,735,621 | 20,688 | 47,906,816 | 53,248 | 32,768 |

以 1 MiB = 1,048,576 字节计，TV 直接下载签名 APK 为 15.61 MiB，手机为 20.20 MiB。按这个口径，TV 在 20 MiB 挑战值内，手机超出 208,065 字节。表中压缩下载是 SDK 的本地估算，没有经过应用商店。两包的 Rust 与 JNA 动态库分别为 10,481,952 和 165,992 字节。手机另有 10,096 字节的 AndroidX Graphics Path。

系统返回的应用代码占用分别为 28.43 和 45.69 MiB，包含 APK、优化编译产物和已解包原生库。应用数据单列，已包含缓存。`du` 可统计 `base.apk`，但无法完整读取 `oat` 子目录，报告将代码目录的两项文件系统统计保留为空。系统统计、文件大小和分配空间不能相加。模拟器的编译策略、系统版本及使用历史都会影响读数，真机安装占用和升级增量待测。

以下在干净的独立模拟器复测。准备两个自行测试签名的副本，按实际路径替换变量。命令不覆盖已有安装。只有[独立仪器包](../apps/android/core-bridge/src/androidTest/java/org/simplelive/bridge/InstalledSizeDeviceTest.kt)在 API 29 以上模拟器使用临时统计权限，查询完成立即归还。两个应用均未申请此权限。

```powershell
$device = 'emulator-5590'
& ./apps/android/gradlew.bat -p apps/android -PoptimizedRust=true :core-bridge:assembleDebugAndroidTest
if ($LASTEXITCODE) { throw '仪器构建失败' }
adb -s $device install --no-streaming -r target/android/build/core-bridge/outputs/apk/androidTest/debug/core-bridge-debug-androidTest.apk
if ($LASTEXITCODE) { throw '仪器安装失败' }
foreach ($app in 'app-tv','app-mobile') {
    $apk = "target/android/size/local-sign-v8/$app-local-measure.apk"
    & "$env:ANDROID_HOME/cmdline-tools/latest/bin/apkanalyzer.bat" apk download-size $apk
    adb -s $device install --no-streaming --abi arm64-v8a $apk
    if ($LASTEXITCODE) { throw '应用安装失败' }
    python -B -X utf8 benchmarks/android/install_size.py --serial $device --app $app --apk $apk --abi arm64-v8a --storage-stats
    if ($LASTEXITCODE) { throw '测量失败' }
}
```

[测量脚本](../benchmarks/android/install_size.py)先比对本机与设备上的 SHA-256、包名和主 ABI，再读取统计。报告写在 `target/android/size/`，省略 `--storage-stats` 可仅做文件核对。临时签名密钥已删除，再次签名时按实际 APK 重新测量。

### 较早的重定位表压缩对照

以下为 2026-12-20 更新进房和同房切换逻辑前的独立对照，不与上方新构建的通用包混算。两个未签名 ARM64 Release 均通过 16 KiB 对齐、原生库、许可、ZIP 结构和调试样本排除检查。两端均含 10,484,128 字节的 Rust 库和 165,992 字节的 JNA 库，手机另有 10,096 字节的 AndroidX Graphics Path。1 MiB 按 1,048,576 字节计。

| 应用 | APK 字节 | MiB | 许可压缩字节 | 与 20 MiB 挑战值比较 |
| --- | ---: | ---: | ---: | --- |
| TV | 16,314,890 | 15.56 | 346,640 | 低于 4,656,630 字节 |
| 手机 | 21,139,756 | 20.16 | 349,515 | 高出 168,236 字节 |

以上默认不开启重定位表压缩。对同一份代码的两个 ARM64 Release 包，另在相同命令追加 `-PpackRustRelocations=true` 做一次对照。两次都先运行对应变体的 `:app-tv:clean :app-mobile:clean`，并在切换前将报告与包保存在构建目录之外。第二次的命令如下。

```powershell
& ./apps/android/gradlew.bat -p apps/android --project-cache-dir "$PWD/target/android/abi/arm64-v8a/gradle-cache" `
  -PseparateAbiOutput=true -Pabis=arm64-v8a -PoptimizedRust=true -PpackRustRelocations=true `
  :app-tv:clean :app-mobile:clean :app-tv:assembleRelease :app-mobile:assembleRelease
python -B tools/android-verify.py --app app-tv --variant release --abis arm64-v8a --separate-abi-output
python -B tools/android-verify.py --app app-mobile --variant release --abis arm64-v8a --separate-abi-output
```

| 应用 | 压缩重定位表后 APK 字节 | MiB | 减少字节 | 与 20 MiB 挑战值比较 |
| --- | ---: | ---: | ---: | ---: |
| TV | 15,872,522 | 15.14 | 442,368 | 低于 5,098,998 字节 |
| 手机 | 20,697,388 | 19.74 | 442,368 | 低于 274,132 字节 |

[Android 构建脚本](../tools/android-native.py)只给最终 Rust 库的链接步骤增加 `-Wl,--pack-dyn-relocs=android`。[NDK r28 构建指南](https://android.googlesource.com/platform/ndk/+/ndk-r28-release/docs/BuildSystemMaintainers.md)说明此格式从 API 23 起可用。项目最低版本为 API 24，未启用要求更新系统的 RELR。用 NDK `llvm-readelf -dW` 核对 ARM64 的 `RELASZ` 为 509,376 字节，试验包的 `ANDROID_RELASZ` 为 69,891 字节。APK 里 Rust 库缩至 10,041,760 字节。两次包内路径相同，逐项解压比对仅这一个库变化。两份试验包仍通过许可与 16 KiB 对齐检查。

为复核最低系统上的加载行为，另为 x86 使用同一选项构建桥接与播放器测试包。两个 APK 内的 Rust 库均含 `ANDROID_REL`，大小 11,451,720 字节，摘要相同。API 24 TV 模拟器上通过 8 项桥接、凭据与存储检查和 8 项 [HEVC 播放器专项](android-media-matrix.md#hevc-flv-设备复测)。随后关掉试验参数重建，x86 与 ARM64 默认库的 SHA-256 均恢复到原四架构构建中的值。

API 33 平板模拟器支持 ARM64 转译。使用 `--abi arm64-v8a` 安装 `core-bridge` 仪器测试 APK，并核对 `primaryCpuAbi`。默认库和压缩库各通过 8 项桥接、凭据与存储检查。压缩测试包内的 Rust 库与两个压缩 Release 中的文件摘要相同，SHA-256 为 `05498eb6594479c3c4ca5f4e3081eb07849a1527df75e1c10be18982c2644943`。

本表只计本地未签名 APK。未测应用市场实际下载量、安装后磁盘占用或升级增量。重定位表压缩仍须评估 ARM64 真机的加载时间和系统兼容性。

## 分发前待核对

1. 对每个拟分发变体复查 `review.json`、签名前后的 APK 文件、各 ABI 的动态库和构建工具注入的代码。核对 JNA 内的 libffi、AndroidX Graphics Path 中的原生代码、Rust 中编译的 SQLite 和其他嵌入组件的具体版本、来源及附加声明。
2. 核对项目及各依赖的对应源码、获取方式和修改说明，尤其是 UniFFI 的生成代码与 OkHttp 中实际使用的 Public Suffix List 数据版本。当前索引记录来源和许可，未制作源码分发包。
3. 复查应用图标、站点标志、商标和目标渠道要求。调试样本由[合成脚本](../tools/android-fixtures.py)生成，来源和哈希位置见[播放复测说明](android-player.md)。如 Android 以后引入 FFmpeg 运行库，需要另行记录配置、ABI、体积、许可和对应源码。

## 调试包增量打包与体积

2026-12-20，更新原生库后，通用电视和手机调试包的 ZIP 条目之间分别有 23,110,714 和 23,102,061 字节间隔。对照 Release 的对应条目区间没有这些空隙。在相同源码、依赖、ABI、Rust 优化选项和签名配置下，只强制重跑打包任务。复测体积时可从仓库根目录运行以下命令。

```powershell
& ./tools/prepare-windows.ps1
& ./apps/android/gradlew.bat -p apps/android --offline -PoptimizedRust=true :app-tv:packageDebug --rerun :app-mobile:packageDebug --rerun
& ./apps/android/gradlew.bat -p apps/android --offline --project-cache-dir "$PWD/target/android/abi/x86/gradle-cache" -PoptimizedRust=true -PseparateAbiOutput=true -Pabis=x86 -PtvHevcDemo=true -PmatrixProfile=720p-hevc :app-tv:packageDebug --rerun
```

| 调试包 | 初次打包，字节 | 重新打包，字节 | 逐项核对的文件数 |
| --- | ---: | ---: | ---: |
| 通用电视 | 76,604,427 | 53,504,241 | 311 |
| 通用手机 | 83,275,326 | 60,181,248 | 339 |
| x86 电视 HEVC 样本 | 45,616,518 | 34,096,520 | 307 |

核对每对 APK 的 ZIP 路径无重复且集合相同，每个条目解压后的 SHA-256 相等，`apksigner` 验签通过，签名证书摘要相同。APK 整体摘要因容器布局改变而不同。初次打包的文件保存在本机 `target/android/v21-incremental/`，交付使用重新打包并再次通过签名、16 KiB 对齐、入口和许可检查的版本。
