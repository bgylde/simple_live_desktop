# Android TV 双模拟器列表交换

[仪器测试](../apps/android/core-bridge/src/androidTest/java/org/simplelive/bridge/LanPairDeviceTest.kt)仅使用合成关注、空分组与带成员分组、历史及普通屏蔽词。默认运行 `connectedDebugAndroidTest` 时跳过本项。只有显式传入 `-e lanPair receiver` 或 `-e lanPair sender` 才会分别监听或发送。网络权限由 [androidTest 清单](../apps/android/core-bridge/src/androidTest/AndroidManifest.xml)声明。

## 运行条件

使用 [Android TV 构建环境](android-tv.md)和两台无个人数据的独立 x86 Android TV 模拟器。接收端为 API 34 的 `SimpleLiveTV`，发送端为 API 24 的 `SimpleLiveTV24`。AVD 目录均位于仓库的 `target/android/avd/`。两端使用各自的隔离虚拟网络和同一次构建的 `core-bridge` 测试包。关闭其他局域网接收会话，确认宿主的 TCP 23234 未被占用。仅在 ADB 使用本机回环监听时运行，禁止将端口开放给外部网络。

发送端固定访问 `10.0.2.2:23234`，经宿主回环上的 ADB TCP 转发到接收模拟器 `127.0.0.1:23234`。接收端沿用[正式会话](../crates/simple_live_sync/src/lan.rs)，在模拟器内启动 TCP 接收和 UDP 发现。宿主只转发 TCP，不转发 UDP 23235。不会接受用户提供的远程服务器地址。消息以明文传输，不含真实房间数据、站点凭据或同步口令。

## 复现

从仓库根目录执行。以下序列号是示例，启动专用 AVD 后按 `adb devices` 和 AVD 名称核对两个角色。仅在已确认身份的隔离模拟器中安装测试包。

```powershell
& ./tools/prepare-windows.ps1
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :core-bridge:assembleDebugAndroidTest
adb devices
$receiver = "emulator-5582"
$sender = "emulator-5584"
adb -s $receiver emu avd name
adb -s $sender emu avd name
$apk = "target/android/build/core-bridge/outputs/apk/androidTest/debug/core-bridge-debug-androidTest.apk"
adb -s $receiver install -r -t $apk
adb -s $sender install -r -t $apk
python tools/android-lan-pair.py --receiver $receiver --sender $sender
```

[宿主调度脚本](../tools/android-lan-pair.py)检查 AVD 位置、启动状态与测试包，使用 `forward --no-rebind` 保留已有映射。启动接收端前，用 Windows 的 `Get-NetTCPConnection` 或其他宿主上的 `lsof` 检查端口仅绑定回环地址。接收端就绪后输出 `SLLAN READY`，最长等候 90 秒。发送端只对连接阶段的网络错误或超时重试，最多十次、间隔一秒。发送列表的 POST 不重试。两端都须成功，脚本结束时撤销本次建立的转发。若宿主进程被外部终止，先检查 `adb forward --list`，只清理可确认属于此次测试的映射。

## 检查内容

每端使用临时 SQLite 文件，接收端另有独立参照库。接收时逐次比对目标库的四份列表和已确认状态。预览不应改变数据库。每份预览都校验回环来源和无覆盖请求。发送前先用 `peer` 和 `verifyPeer` 两次核对对端身份，另用已取消的 `SiteRequest` 验证发送失败。

| 顺序 | 列表 | 期望结果 |
| --- | --- | --- |
| 1 | 历史 | 预览 1 条，释放计划，接收库仍全空。 |
| 2 | 分组 | 先合并 2 组，保留空组及尚未到达的关注成员。 |
| 3 | 关注 | 合并 1 条，关联既有分组，保留 Emoji 和毫秒时间。 |
| 4 | 历史 | 重新接收同一条历史，明确合并 1 条。 |
| 5 | 屏蔽词 | 明确合并 2 个词。 |
| 6 | 屏蔽词 | 新增 0、重复 2，丢弃计划，保留上一次撤销点。 |

每次确认后再次使用同一句柄应返回已失效。六份列表分两轮发送，中间等待两秒，让接收端有时间轮询最多暂存四份的收件箱。分组先于关注到达，避免相邻关注与分组触发[联合预览](android-sync.md)。结束时核对队列为空，重复停止接收，确认已停止的会话拒绝继续查询。撤销应移除两个屏蔽词，其他三张表不变。第二次撤销返回零。

## 验证结果与边界

2026-12-20 在 Windows x64 上运行 `python tools/android-lan-pair.py --receiver emulator-5582 --sender emulator-5584`。API 34 x86 接收端与 API 24 x86 发送端均通过，覆盖上表六次真实 TCP 传输。宿主转发仅监听回环地址，测试结束后已移除本次映射。另用生成的 UniFFI 宿主绑定离线重放六步，预览计数、逐表字节和撤销结果符合预期。

此路径未验证两台实体设备的无线网络、UDP 广播发现、不同路由器的隔离策略或旧 Flutter 客户端的交互。
