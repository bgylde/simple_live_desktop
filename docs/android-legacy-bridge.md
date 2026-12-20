# Android TV 旧版列表迁移

仅[覆盖升级测试包](android-tv-upgrade.md)沿用旧版 TV 包名。新版正式包 `com.simple_live.tv` 和调试包 `com.simple_live.tv.debug` 独立安装，无法直接读取旧版的私有文件。

在保留旧目录的测试环境中，在设置里选择“从旧版 TV 迁移”，核对预览后再决定是否合并。初始焦点是取消。完成后可在“局域网同步与导入”里选择“撤销上次列表更改”。旧文件保持原样。

只适用于覆盖升级后仍保留旧版应用私有目录的安装。新装、清除应用数据或使用不同应用 ID 时可能找不到列表，可改用[局域网和文件交换](android-sync.md)。本页记录的是存储层和绑定验证，签名与安装结果另见 [Android TV 开发版](android-tv.md)。

## 只读范围

依据[旧 TV 1.6.5+10605 基线](BASELINE.md)中的 Hive 2.2.3 适配器。[Android 调用端](../apps/android/app-tv/src/main/java/org/simplelive/tv/LegacyTvMigration.kt)只传入本应用 `dataDir/app_flutter` 的绝对路径。[Rust 读取器](../crates/simple_live_store/src/exchange/legacy_tv/hive.rs)按文件名白名单查找，不枚举目录，不读账号、偏好或其他盒子，不创建旧目录、锁文件或修复文件。桌面 UWP 的 REGF 读取器和这里的 Flutter Hive 格式各自独立。

| 旧版盒子 | 文件 | 接受的值 |
| --- | --- | --- |
| `TVFollowUser` | `tvfollowuser.hive` | 自定义类型 1，磁盘编号 33。读取 ID、房间号、站点、昵称、头像和添加时间。 |
| `TVHostiry` | `tvhostiry.hive` | 保留旧版拼写。自定义类型 2，磁盘编号 34，末字段为观看时间。 |
| `TVDanmuShield` | `tvdanmushield.hive` | 字符串键和值必须一致。普通词按原文迁移，正则和不兼容项留在旧文件中。 |

每个文件限 8 MiB，每帧限 64 KiB，每盒最多 20 万帧、同时 5 万个有效键。逐帧检查小端长度、CRC32、字符串键、UTF-8、字段编号和类型、正文完整消费及房间键一致性。Hive 写入同键取最后一帧，纯键删除帧移除该键。重放时即使后面有更新或删除，也会检查前一帧的完整性。空文件按空盒处理。三个文件均不存在时返回未找到。拒绝符号链接、非普通文件和有对应 `.hivec` 的未完成压缩。任一盒子截断、校验错误、未知类型、非法日期或超过读取上限时整批拒绝，不提交其他盒子。

## 预览、合并和撤销

[LiveLibrary](../crates/simple_live_ffi/src/library.rs) 的 `previewLegacyTv(directory)` 返回 `LegacyTvSummary` 和单次使用的 `plan`。只能显式调用 `mergeLegacyTv(plan)` 合并，丢弃预览时释放句柄。没有整表替换入口。三个文件的存在状态和 SHA-256、数据库连接身份、本地及外部修改版本在确认时都会重新核对。核对失败后需要重新预览。

- `favorites`、`history`、`keywords` 各为新增数。站点与房间号共同标识一间房。保留前导零，不发起网络查询，不猜测别名。已有关注保留本地名称、头像、添加时间和分组。新头像沿用列表交换的脱敏规则。
- `updatedHistory` 只计入可以确认更晚的观看时间。Hive 日期类型 16 和 18 都携带 Unix 毫秒，按 UTC 毫秒表示同一时刻。比较本地带时区的历史时按实际时刻判断，只推进时间，保留原有房间资料。本地无时区的历史保留原值并计入不支持项。
- `skipped` 记录重复项和已决定保留的本地项。`unsupported` 包括不支持的站点或房间字段、无法确定先后的历史、首尾斜杠且长度大于 2 的旧正则、会因裁剪改变含义的词及超长词。词表沿用每项 64 个 UTF-16 码元、合并后最多 256 项的限制。若超过总量，不擅自选取部分词，整组新增词计为不支持。
- `conflicts` 统计同键但字段不同的关注与历史，已分别计入更新、保留或不支持项。实际写入量为前三项新增数与 `updatedHistory` 之和。

[存储层](../crates/simple_live_store/src/exchange/legacy_tv.rs)复用 SQLite 的持久化撤销记录。预览保留原值，确认时核对旧值，并在同一个立即事务内写入房间、词表和恢复所需的撤销数据。任一步失败都会回滚。重复导入无变化时保留上一次撤销点。重启后 `undo()` 仍能同时恢复三类数据。后续编辑过的记录不会被旧快照回写。下一次列表交换会替换这一个撤销点，不另存无限增长的 ZIP。

## Windows 宿主复现

按[旧 TV 隔离构建](BASELINE.md#旧版-tv-隔离构建)准备锁定版本的 Flutter 工程和依赖。从仓库根目录执行以下 PowerShell。已有合成夹具时可省略生成步骤。

```powershell
& ./tools/prepare-windows.ps1
$env:PYTHONUTF8 = '1'
python tools/android-legacy-fixture.py
cargo test --locked --offline -p simple_live_store --lib exchange::legacy_tv::tests
cargo test --locked --offline -p simple_live_ffi --lib legacy_tv -- --include-ignored
```

[夹具生成脚本](../tools/android-legacy-fixture.py)在隔离副本中调用旧工程的[真实适配器测试](../tools/fixtures/legacy_tv_test.dart)，只使用合成数据，输出到 `target/android/legacy-tv-fixture/boxes`。不得以用户的应用数据替换夹具。

| 验证项 | Windows x64 Debug 结果 |
| --- | --- |
| 真实 Hive 三盒 | 关注 441 字节、历史 218 字节、词表 153 字节。预览新增 2 个关注、1 条历史、2 个普通词，1 条正则不支持。重复写入的昵称取最后版本，已删除记录未恢复。首次写入 5 条，重开后重复写入 0 条，撤销 5 条。前后三份输入逐字节一致。 |
| 原生与桌面往返 | 通过原生 LiveLibrary 导出 JSON，桌面 Store 预览并合并，导出后再经独立原生库确认，三个列表字节一致。另用[分块 ZIP 检查](../crates/simple_live_ffi/src/library/tests/legacy_zip.rs)以 29 字节为一块传回，逐表确认、重开后再导入，保留 Emoji、UTC 毫秒和普通词。时差 1 毫秒的跨时区较旧历史未覆盖本地新记录。 |
| 低存储和部分失败 | 对临时数据库设置 `PRAGMA max_page_count`，在迁移 2048 条历史时触发 SQLite 的 `SQLITE_FULL`。重开后无半写，先前撤销点仍有效。另在最后更新词表时触发 SQL 错误，验证两张房间表一起回滚。没有填满宿主或 Android 设备磁盘。 |
| 损坏、边界和并发 | [存储层测试](../crates/simple_live_store/src/exchange/legacy_tv/tests.rs)覆盖帧截断、逐字节损坏、错误类型和长度、畸形日期、键值不一致、非文件和超限、追加与删除、源文件改变、不同数据库连接和后续手动编辑。绑定测试覆盖错误映射及句柄仅能使用一次。 |

这些测试调用 Rust 中的绑定实现与桌面存储模块。Android 上的遥控器焦点、页面退出、同签名覆盖安装和独立开发包需要另跑[设备测试](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/LegacyTvDeviceTest.kt)。实际低存储设备、断电、其他旧版适配器以及正式签名升级仍需分别核验。

## 旧版字符串字段

旧版 TV 1.6.5 和手机的关注及历史模型都直接把 `userName`、`face` 传给非空字符串参数。旧手机恢复 WebDAV 关注时先清空本机列表，再逐条反序列化。导出的字段若为 `null`，旧版可能只恢复部分列表。外发记录需要保留这两个字符串。WebDAV 另存时先验证原表，再补齐缺失内容，避免把不合法的字段类型误判为可以上传或保存。

- 正常头像地址仅保留路径。含登录信息或无法安全导出的地址，连同缺失的头像或昵称，一律用一个 ASCII 空格表示。本版合并这些记录时保留现有值。新记录没有可保留的资料时使用空字符串。
- 显式空字符串仍可清空已有字段。旧版模型会原样保留单个空格，不理解本版的缺失标记。它也可能显示空白的昵称或头像。若手工清理文件里的空格，再次导入的含义会改变。

2026-12-20 通过本机隔离副本运行 [Flutter 夹具](../tools/fixtures/legacy_tv_test.dart)，5 项通过。关注和历史模型各验证 9 种昵称与头像组合的两次序列化往返，另各验证 4 种字段遗漏或为 `null` 时抛出类型错误。原有三个 Hive 夹具的摘要不变。默认 Flutter 引擎与旧工程缓存不符，复测使用 `python tools/android-legacy-fixture.py --flutter D:/fvm/versions/3.38.3/bin/flutter.bat`。增加 `--with-mobile-models` 参数后，同一环境下 9 项通过。脚本从已校验的旧版归档中仅取手机 1.11.4+11104 的两个模型和各自生成的适配器文件，使用 TV 测试环境的依赖执行。两端共 36 组字符串组合、16 组缺失或空值反例，另核对手机关注分组字段。没有运行旧手机整包、手机 Hive 或跨端网络恢复。
