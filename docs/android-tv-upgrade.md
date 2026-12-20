# Android TV 覆盖升级回归

## 使用范围

正式版用户请保留原应用和数据。新版正式包 `com.simple_live.tv` 和调试包 `com.simple_live.tv.debug` 均与旧应用独立安装，不能读取旧应用的私有目录。只有隔离模拟器的 `legacyUpgradeCheck` 专用构建保留旧包名，供验证同签名覆盖后设置中的“从旧版 TV 迁移”功能。[列表规则](android-legacy-bridge.md)说明预览、合并与撤销。[旧手机偏好](android-tv-config.md)从用户选择的文件单独导入。

## 同调试签名验证

2026-12-20 在 Windows 的全新 Android TV API 34 x86 模拟器上验证。旧包为[隔离构建的 Flutter TV 1.6.5](BASELINE.md#旧版-tv-隔离构建)，包名 `com.xycz.simple_live_tv`，版本码 10605。新版的专用测试包共用隔离目录中的 Android 调试签名。测试版本码 10606 仅用于比较 Android 升级行为。未使用发布密钥，未确定公开版本号。

| 检查 | 结果 |
| --- | --- |
| 原应用和开发包并存 | 在空设备安装旧 APK，通过 `run-as` 向空的 `app_flutter` 放入合成文件，再安装普通开发包。两个 UID 不同，开发包无法读取旧版文件。 |
| 原包覆盖 | 在宿主核对两个 APK 的调试签名与包名，在设备执行 `adb install -r`。旧 UID、开发包 UID 均未变，三个 Hive 文件逐字节一致。 |
| 遥控器 | 以本地频道启动新版。菜单键打开设置，方向键到达“从旧版 TV 迁移”。预览后返回，三个目标列表均为空。 |
| 写入与恢复 | 确认写入 2 个关注、1 条历史和 2 个普通屏蔽词。旧正则保留在原文件。再次预览无可写入项。撤销恢复空库，重做后内容正确。三份原文件仍逐字节相同。 |

旧包只在 ARM64 包含完整 Flutter 和播放器库。此处通过 Android 包管理器安装旧 APK，未运行旧应用界面。数据由 Flutter 测试调用旧版真实适配器写入，覆盖同键重写、删除、中文、表情和时间。该实验验证包管理器、应用沙盒及原生迁移链路，实体设备、正式签名及长期使用产生的旧数据库仍需另测。

## 本地复现

准备[旧 TV 隔离工程](BASELINE.md#旧版-tv-隔离构建)、普通 [Android TV 构建环境](android-tv.md)以及 `system-images;android-34;android-tv;x86`。将 Flutter 3.38.3、Android 的 Java、ADB、emulator 和 avdmanager 加入本次终端的 PATH。旧工程的 `ANDROID_USER_HOME` 应指向 `target/flutter-baseline/android`，只在旧工程隔离构建时设置。新工程的专用升级构建仅引用其中的 `debug.keystore`。从仓库根运行。

```powershell
& ./tools/prepare-windows.ps1
python -B -X utf8 tools/android-legacy-fixture.py
& ./apps/android/gradlew.bat -p apps/android -PoptimizedRust=true :app-tv:assembleDebug
& ./apps/android/gradlew.bat -p apps/android --project-cache-dir "$PWD/target/android/legacy-upgrade/gradle-cache" -PoptimizedRust=true -Pabis=x86 -PlegacyUpgradeCheck=true :app-tv:assembleDebug :app-tv:assembleDebugAndroidTest
```

专用包位于 `target/android/legacy-upgrade/`。同时隔离 Gradle 项目缓存，避免任务切换输出目录时清理上一次的普通调试包。启用该属性时，仅允许以上两个 TV Debug 组装任务，关闭 TV Release 变体。普通构建、应用版本和输出位置不变。**禁止将专用升级包安装到日常设备。**

```powershell
$env:ANDROID_AVD_HOME = (New-Item -ItemType Directory -Force target/android/avd).FullName
$name = "SimpleLiveTVMigration" + (Get-Date -Format yyyyMMddHHmmss)
$avd = Join-Path $env:ANDROID_AVD_HOME "$name.avd"
$port = 5580
$serial = "emulator-$port"
if ((adb devices) -match "^$serial\s") { throw "请选用空闲的模拟器端口" }
"no" | avdmanager create avd --name $name --package "system-images;android-34;android-tv;x86" --device tv_1080p --path $avd
if ($LASTEXITCODE -ne 0) { throw "创建测试设备失败" }
Start-Process -WindowStyle Hidden "$env:ANDROID_HOME/emulator/emulator.exe" -ArgumentList @("-avd",$name,"-port",$port,"-no-snapshot","-no-window","-no-audio","-gpu","swiftshader_indirect","-no-boot-anim")
adb -s $serial wait-for-device
while ((adb -s $serial shell getprop sys.boot_completed) -ne "1") { Start-Sleep -Seconds 2 }
python -B -X utf8 tools/android-legacy-upgrade.py --serial $serial
if ((adb -s $serial emu avd name | Select-Object -First 1).Trim() -eq $name) { adb -s $serial emu kill }
```

[升级脚本](../tools/android-legacy-upgrade.py)仅接受指定目录下名称为 `SimpleLiveTVMigration` 或带数字后缀的空白测试 AVD。检测到已有应用即退出，不执行卸载、清除数据或降级。合成 Hive 样本与[仅测试 APK 使用的固定输入](../apps/android/app-tv/src/androidTest/assets/legacy-tv.json)逐字节比对。日常仪器测试中，[LegacyTvDeviceTest](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/LegacyTvDeviceTest.kt)使用隔离缓存和临时数据库，不写入应用的旧版目录。
