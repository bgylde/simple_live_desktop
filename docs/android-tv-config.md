# Android TV 从旧版手机导入部分弹幕偏好

## 操作

1. 在支持导出配置的旧版手机应用中，将 `simple_live_config.json` 保存到用户可选取的本地位置。该文件可能还含私人设置，请妥善保管。
2. 在电视主界面打开“设置 → 播放与弹幕 → 从旧版手机配置导入弹幕偏好”。在系统文件选择器中选取单个本地 JSON 文件。此入口不在播放中的快捷菜单。
3. 核对要变更的项目、电视原值和新值。无法精确匹配的档位会列出项目名。默认焦点在“取消”。按返回、取消或在确认前离开预览，不会写入偏好。
4. 选择“确认导入”后，下一次进入播放器使用所选偏好。要恢复时，在同一菜单中选择“撤销上次偏好导入”，核对将恢复的项目，再选择“确认恢复”。

文件选择器由设备系统提供。应用请求仅显示本地文档，只读用户选择的 `content` URI，不保留长期访问权限，不扫描目录，也不上传、复制或修改原文件。没有文件选择器的电视将提示当前不可用。原文件、电视本地列表与偏好撤销记录分开管理。

## 字段映射

旧手机 [Flutter 导出实现](https://github.com/xiaoyaocz/dart_simple_live/blob/613574f161cc248c97f25c529400c21a8da500fc/simple_live_app/lib/modules/settings/other/other_settings_controller.dart#L156-L176) 写入整个设置对象。这里按[手机端弹幕设置](https://github.com/xiaoyaocz/dart_simple_live/blob/613574f161cc248c97f25c529400c21a8da500fc/simple_live_app/lib/modules/settings/danmu_settings_page.dart)和[电视端档位](../apps/android/app-tv/src/main/java/org/simplelive/tv/PhoneOptions.kt)取交集。

| 手机 `config` 字段 | 来源类型与范围 | TV 目标 | 可导入的 TV 值 |
| --- | --- | --- | --- |
| `DanmuEnable` | 布尔值 | `enabled` | 开、关 |
| `DanmuSize` | 8 至 48 的数字 | `size` | 14、16、18、20、22、26、30 dp |
| `DanmuArea` | 0.1 至 1 的数字，乘 100 | `area` | 25%、50%、75%、100% |
| `DanmuOpacity` | 0.1 至 1 的数字，乘 100 | `opacity` | 30%、50%、70%、85%、100% |

只按十进制精确匹配。比如 `DanmuArea=0.8` 在手机端有效，但 TV 没有 80% 档位，因此保留电视上的原值。缺失项不重置。手机弹幕滚动时长与 TV 速度百分比、手机默认网络画质与 TV 按站点记住的画质 ID、手机默认倒计时与 TV 当前会话的关闭计时均有差异，暂不转换。播放器、遥控器行为、屏蔽词、正则表达式、账号和其余字段均不导入。

## 文件校验与恢复边界

[读取器](../apps/android/app-tv/src/main/java/org/simplelive/tv/PhoneConfig.kt) 使用 Android JsonReader 严格模式。文件为不超过 256 KiB 的 UTF-8 JSON，允许开头带 BOM。要求顶层 `type="simple_live"`、整数 `version=1`、`platform` 为 `android` 或 `ios`，`config` 和 `shield` 为对象。可选的 `time` 为非负整数。顶层和配置对象分别最多 64、512 个字段，拒绝其中的重复键、已支持字段类型错误或越界。其他配置项只计数，屏蔽词对象整段跳过。格式参照[桌面端 v1 解析器](../apps/simple_live_desktop/src/exchange/config.rs)及[合成测试](../apps/simple_live_desktop/src/exchange/config/tests.rs)。不接受 ZIP、旧 TV Hive 文件或桌面配置。

预览在后台解析，只保留支持的偏好、统计、电视偏好基线和进程内的文件摘要。确认时重新读取并校验摘要、电视四项偏好和已有撤销记录。任一变化都会中止并要求重新预览。未知字段名、原文、URI 和文件摘要不写入持久化备份。

[写入逻辑](../apps/android/app-tv/src/main/java/org/simplelive/tv/PhoneConfigStore.kt) 使用现有的 `tv` SharedPreferences。先记录本次将更改的字段、旧值、是否从未设置以及导入值，再与变更一起通过一次 Editor 提交。若提交报告失败，会尝试恢复先前的内存值及撤销记录，并提示检查存储空间。重复导入没有变化时不提交，也不覆盖原有撤销记录。只保存最近一次有变化的偏好导入。撤销时仅还原当前值仍等于导入值的字段，保留后来被改成其他值的项。原先从未设置的键会删除，恢复使用默认值。该操作不触碰列表数据库。

## 复测

从仓库根目录使用 PowerShell。设备例子为 x86 Android TV 模拟器，按实际设备替换 ABI 与序列号。

```powershell
& ./tools/prepare-windows.ps1
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :app-tv:testDebugUnitTest :app-tv:assembleDebug :app-tv:assembleDebugAndroidTest
$serial = 'emulator-5584'
$apk = 'target/android/build/app-tv/outputs/apk'
adb -s $serial install -r "$apk/debug/app-tv-debug.apk"
adb -s $serial install -r "$apk/androidTest/debug/app-tv-debug-androidTest.apk"
adb -s $serial shell am instrument -w -e class org.simplelive.tv.PhoneConfigDeviceTest com.xycz.simple_live_tv.debug.test/androidx.test.runner.AndroidJUnitRunner
```

[PhoneOptionsTest](../apps/android/app-tv/src/test/java/org/simplelive/tv/PhoneOptionsTest.kt) 校验档位、无舍入转换、默认值和撤销筛选。[PhoneConfigDeviceTest](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/PhoneConfigDeviceTest.kt) 使用独立的临时偏好文件和内存合成 JSON，验证预览取消、确认、恢复、重复导入、输入或本地变化、格式损坏以及提交报告失败后的回滚。设备用例直接向读取器提供合成流，实际系统文件选择器、第三方存储提供者行为和真实存储空间耗尽仍需另行验证。

2026-12-20 本机记录，独立 Kotlin 编译与 JUnitCore 运行的 3 项映射测试通过。Android TV API 24 x86 模拟器上，偏好仪器测试的 5 项均通过。该结论只针对这两个偏好测试类。
