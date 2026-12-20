# Apple 本地列表交换与普通屏蔽词

P9-01 的 [SwiftUI 文件页](../apps/apple/SimpleLive/LibraryFilesView.swift) 与[普通屏蔽词编辑页](../apps/apple/SimpleLive/KeywordEditor.swift)共用同一个 [RoomStore](../apps/apple/SimpleLive/LiveDirectory.swift)。Windows 上验证了宿主绑定及合成数据，Apple 文件选择器、Swift 编译、设备文件权限与直播过滤尚未实测。

## 手工编辑普通屏蔽词

1. 打开“设置 → 普通屏蔽词”，或从直播间下方或侧栏点“普通屏蔽词”。逐行添加、修改和删除。输入只在当前页面保留，未确认直接离开会放弃草稿。
2. 点“核对”。忽略空行、首尾空白和重复词，拒绝制表符等控制字符。普通词按 UTF-8 原值去重，保留首个出现的写法。组合字符与外观相同的预组字符可以分别匹配。草稿和编码后的数组均限 64 KiB，去重后最多 256 个词，每个词最多 64 个 UTF-16 单元。超长输入不截断。
3. 查看新增、移除和忽略重复的数量，再确认保存。删除最后一个词会显示“清空全部普通屏蔽词？”并要求点“确认清空”。只有本机主动编辑能这样清空，文件和 ZIP 中的空表不能用于整表覆盖。仅重排、重复或空白变更不写入，也不会消耗上次撤销机会。
4. 保存后可以直接点“撤销本次保存…”。离开页面后可在“导入与导出”撤销最近一次写入。导入和保存共用一个持久撤销记录。写入前同时核对进程内确认序号和已读取的原词表。发生冲突时保留已提交的内容，用户可放弃草稿并重新读取。

普通词只进行字面匹配。`.*` 或 `/a.+/` 在普通词表中仍是原文字串。这里不创建、转换或导出正则规则。存储由 Rust 的 `LiveLibrary.saveKeywords` 负责，其他偏好沿用原值。文件导入继续使用共享的预览与确认流程。

## 使用步骤

1. 进入“设置 → 导入与导出”。默认选择 ZIP。也可以选择关注、分组、历史或普通屏蔽词的 JSON 单表。
2. 点“选择文件并预览”。ZIP 只列出存在的白名单列表，选定一张后生成预览。导入关注时保留条目附带的分组。如需空组与独立成员关系，请另行导入分组表。每次选一张表确认，新写入会替换上次撤销点。
3. 预览分别列出新增、冲突、合并将更新的冲突项，以及跳过的重复、相同、无效和不支持项。展开“待核对的来源序号”可每页查看 32 项，超过 8 页可拖动滑块跳页。序号从 1 开始，不显示地址。四站别名与同站直链在本机识别，短链、混合文案和跨站链接需先核对。已有关注合并时保留本机添加时间。历史只更新更晚的记录，无时区时按本地时间比较并保留原值。
4. 点“合并到本机…”后再次确认才会写入。未涉及的本机记录保留。共享层允许覆盖时才显示“整表覆盖…”，单列移除数并要求再次确认。覆盖可能替换较新的历史。分组表的移除数只统计整组，即使显示为零，也可能移除未列出的成员关系，关注记录仍保留。关闭确认框可继续预览，点“取消”丢弃未提交的快照。
5. “撤销最近一次导入或词表保存…”需要确认。写入与撤销记录在同一 SQLite 事务中提交。没有实际更改的操作不会显示，旧宿主提交空计划也会保留上次撤销点。随后单独编辑过的条目不会被撤销，重启后仍可撤销最近一次有效写入。
6. 导出会从本机数据库生成新内容，由系统文件选择器决定保存位置。输出是明文个人列表，请保存在可信位置并保留原始备份。没有读写其他应用的沙盒、Hive、Keychain 或设备设置。当前入口不提供账号、局域网、WebDAV 或正则规则迁移。

## 输入和生命周期

| 类型 | 约束 |
| --- | --- |
| 关注和历史 JSON | UTF-8 数组，最多 8 MiB、5 万条。以站点与房间号区分，未知站点、错误时间等记录可能跳过。 |
| 分组 JSON | UTF-8 数组，最多 8 MiB，使用共享分组与成员关系格式。 |
| 普通屏蔽词 JSON | 最多 64 KiB，UTF-8 字符串数组。最多 256 个不同词，每个词不超过 64 个 UTF-16 单元。字面量 `.*` 只屏蔽包含这两个字符的文本。正则对象不能当作普通词导入。 |
| ZIP | 最多 32 MiB。共享层检查中央目录与重复成员，最多 32 项。识别根目录 `SimpleLive_follows.json`、`SimpleLive_Tags.json`、`SimpleLive_histories.json`、`SimpleLive_blocked_word.json`。至少要有关注、历史和普通屏蔽词中的一表，不能只有分组。成员沿用旧版 `{"data":[…]}` 包装，每份数组最多 8 MiB。账号、设置和其他路径不会解压或转存。独立 JSON 直接使用数组。 |

[读取入口](../apps/apple/SimpleLive/LibraryFile.swift)仅在系统授权的访问期间使用文件 URL，通过 NSFileCoordinator 协调普通文件的读取，分块上限 64 KiB，同时核对声明大小与实读字节。ZIP 分批交给 `ZipImport`，不在磁盘解包。导出 ZIP 用 `listBackup` 和 `readChunk` 重新编码四表，交给 SwiftUI FileDocument 前在内存汇总。文件大小限制不代表峰值内存，绑定、压缩器和系统导出器可能另外分配缓冲区。

取消、离开和进入后台都会废弃未确认预览，取消尚在读取的任务，旧结果不能触发新写入。文件提供者正在执行的同步读取和 Rust 解析可能需要等当前调用返回。确认后不再读取源文件，使用预览时的快照。Rust 在写入前校验数据库版本。撤销另比对当前进程的导入序号，防止撤销另一窗口刚刚写入的批次。已明确确认的事务允许完成，界面退出不等于撤销。页面不保存文件书签，不记录文件路径、原文或账号信息。

直播间首次需要聊天或弹幕时读取同一份普通词表，读取失败时暂停互动并允许重试。聊天与付费留言交给 Rust 的 `ChatListConfig`，屏幕弹幕交给 `OverlayConfig`。编辑保存、导入和撤销后通知直播间刷新，词表改变时清空旧列表、置顶内容及旧绘制批次，更新过滤版本。过滤更新不新建播放器或重新订阅聊天，列表与弹幕开关仍相互独立。合成弹幕演示的原有过滤选项保持独立。

## 离线验证

先按 [Apple 构建说明](apple.md#验证绑定) 准备对应的宿主绑定，以下脚本不构建 Rust，不访问站点。

```sh
python3 -B apps/apple/Tests/check-files.py
python3 -B apps/apple/Tests/check-live.py
python3 -B apps/apple/Tests/check-danmaku.py --syntax
```

Windows 使用 `python -B -X utf8` 运行。语法解析依赖本机已有的 `target/apple/syntax`。本次 [check-files.py](../apps/apple/Tests/check-files.py) 通过 Python 绑定检查四表 JSON 与内存 ZIP、分块传输、空文件、错误类型、超限词表、坏包、成员路径、未知设置跳过、时区、中文与 Emoji、过期预览、重复确认、覆盖后重开撤销、重复导入保留撤销、合并保留本机添加时间和 100 条来源中 75 个待核对序号。导入词表后向真实 Rust 排版接口发送 5 条合成消息，过滤 3 条，保留 2 条。没有连接聊天室，不能据此确认 Apple 端聊天显示、付费留言或控件交互。

编辑回归使用原有 Python 绑定和支持本机显式清空的 Windows Debug DLL，在 `target/apple` 下的临时目录核验中文、特殊符号、组合字符、长 Emoji、删除最后一个词、清空后重启撤销、旧预览失效、拒绝空表覆盖和 ZIP 往返。另在临时 SQLite 库加入合成的正则字段及其他设置，核对保存、清空和撤销后仍保持原值，关注、分组和历史的导出也保持一致。旧宿主库会拒绝空表保存，复测前请重新生成匹配的宿主绑定和动态库。

Mac 上可另运行 [LibraryFileTest.swift](../apps/apple/Tests/LibraryFileTest.swift)，使用指定目录内的临时库验证 Swift 文件读取、取消、预览快照、旧草稿拒绝、去重和长度边界、手动清空、撤销、列表过滤版本和 ZIP 恢复。Windows 未运行该程序。

```sh
xcrun swiftc -parse-as-library -I target/apple/check \
  target/apple/check/simple_live_ffi.swift apps/apple/SimpleLive/LiveDirectory.swift \
  apps/apple/SimpleLive/LibraryFile.swift apps/apple/Tests/LibraryFileTest.swift \
  target/debug/libsimple_live_ffi.a -framework Security -framework SystemConfiguration \
  -framework CoreFoundation -liconv -lz -lresolv -o target/apple/check/LibraryFileTest
target/apple/check/LibraryFileTest target/apple/check
```

设备上还需验证文件选择器取消、读写权限、低存储、导出中途取消、导入期间切换后台和双窗口并发确认。分别从设置和直播间编辑合成词，验证键盘收起、撤销、清空二次确认、未保存退出和旧草稿冲突。检查仅开聊天、仅开屏幕弹幕、同时开启及关闭两者，确认撤销后能恢复显示，播放器没有重启，示例不受影响。
