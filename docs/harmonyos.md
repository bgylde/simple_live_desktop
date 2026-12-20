# HarmonyOS 原生接入检查

2026-12-20，Windows x64。**H0、H1 在宿主上部分验证**。已检查 SDK、Rust 目标和锁定依赖，在 Windows 上通过 C 和桌面 Node-API 调用同一 Rust 样例。鸿蒙手机和平板的目标 `bundleName` 为 `com.simple_live.app`。目前尚无 AppScope 配置或可供设备加载的鸿蒙产物。目标设备是 HarmonyOS 5 及以上 ARM64 手机和平板，最低可用系统版本待真机验证。电视端见 [Android TV 开发版](android-tv.md)。

## 主机与目标

| 检查项 | 结果 | 对接入的影响 |
| --- | --- | --- |
| Rust | 工作区固定 rustc 1.100.1，提交 `20ddd0171`，LLVM 23.1.5，宿主 `x86_64-pc-windows-msvc` | 能查询 `aarch64-unknown-linux-ohos` 的配置。已装目标只有 Windows 与四个 Android ABI，OHOS 的目标标准库目录不存在。 |
| 目标配置 | `target_arch="aarch64"`、`target_pointer_width="64"`、`target_os="linux"`、`target_env="ohos"`、`target_family="unix"` | 已排除桌面 Linux 的凭据与聊天依赖。保留共享 Unix 分支，仍需逐项编译验证。 |
| 本机 SDK | `E:\HarmonyOS\openharmony\9` 中的四份 `oh-uni-package.json` 均为 API 9、3.2.12.5，组件为 ets、js、previewer、toolchains。另有 HMS Core 3.1.0 和旧版 hdc。 | 在此目录树未发现对应 Native SDK、目标 Clang、归档工具、sysroot、`ohos.toolchain.cmake` 和 Node-API 原生头文件。 |
| 主机工具 | 默认 PATH 可见 CMake 4.2.0、Node 24.19.0、MinGW Clang 21.1.5。运行 `prepare-windows.ps1` 后使用 VS Clang 22.1.3、Ninja 1.13.2 和 MSVC 工具链。 | PATH 未找到 hdc、ohpm、hvigor。VS 的 Clang、llvm-ar 和 ld.lld 是宿主工具，仍缺鸿蒙目标的 SDK 与链接配置。 |
| 工程与设备 | [宿主原型](../apps/harmonyos/) 包含 C 头、Rust 实现、桌面 Node-API 扩展和对照测试。未启动设备服务。 | 尚无 ArkUI 工程、鸿蒙 Node-API 模块、HAP 签名、安装或目标加载结果。未测设备回调、画面、音频和能耗。 |

## 依赖检查

原先 `target_os="linux"` 也会选中 OHOS，额外引入 oo7、smol、zbus、native-tls、openssl 和 openssl-sys。桌面分支现使用 `all(target_os = "linux", not(target_env = "ohos"))`。本轮加入 FLV 后重新读取十份 OHOS 特性树，均未包含上述依赖、GPUI、桌面播放器或密钥环。对照另读取四份 Linux x86_64 和四份 Android ARM64 特性树，共 18 份，退出码均为 0。

| 包 | OHOS 包名数量 | 交叉编译前检查 |
| --- | --- | --- |
| `player-core`、`simple_live_exchange`、`simple_live_danmaku` | 1、1、7 | 先测离线状态、交换格式与弹幕排版，交换另测 `serde_json` 特性。 |
| `player-net` | 91 | 依赖 rustls 0.23.49、ring 0.17.14、Tokio 与 WebPKI 根。需验证目标 C 工具链、随机源、DNS、HTTPS 和取消。 |
| `simple_live_store` | 47 → 48 | 旧 TV 导入增加 crc32fast，FFI 已有这项间接依赖。rusqlite 0.44.0 选用打包的 SQLite。需验证 libsqlite3-sys 0.41.0 的目标 C 编译及沙盒数据库读写。 |
| `simple_live_sites` | 177 → 101 | [账号实现](../crates/simple_live_sites/src/account.rs)在 OHOS 只使用内存会话。系统凭据存取返回 Storage，未接入安全存储前不写文件。 |
| `simple_live_chat` | 205 → 126 | [连接逻辑](../crates/simple_live_chat/src/client.rs)保留 rustls 和 WebPKI 根。OHOS 的[斗鱼直连入口](../crates/simple_live_chat/src/lib.rs)先校验房间号，随后在启动线程前返回 Unavailable，FFI 映射为 Unsupported。待验证宿主 WSS 后可显式接入 `douyu_host`。 |
| `simple_live_sync` | 194 → 127 | [WebDAV](../crates/simple_live_sync/src/webdav.rs)仅允许本次输入的临时凭据或匿名访问，读取系统密钥环返回 Credential。另需验证网络接口枚举、局域网权限及停止监听。 |
| `simple_live_flv` | 1 | 纯 Rust 增量解封装。未在 OHOS 上验证样本缓冲、时钟、视频面或音频。 |
| `simple_live_ffi` | 248 → 176 → 177 | 隔离桌面依赖后为 176，加入 `simple_live_flv` 后为 177。宿主 C ABI 直接链接其 Rust 库。目标构建仍需隔离 UniFFI 并适配鸿蒙 Node-API。 |

表中数值按 `cargo tree --frozen -e features --prefix none` 去重包名，包含自身、开发与构建依赖。箭头记录桌面依赖隔离、共享 FLV 和旧 TV 导入各阶段的变化。旧 TV 导入接入后复查 18 份树，锁文件 SHA-256 为 `25dcdcb69e55d26e4dd40c6102198d39afeca3c1088505d87d8ac444e52d0987`。

与隔离桌面依赖后的本地快照逐行比较，三个目标的 sites、chat、sync 共九份树不变，三个 FFI 树的包名都仅增加 `simple_live_flv`。本轮 Linux、Android 按 sites / chat / sync / ffi 顺序分别为 177 / 205 / 194 / 249 和 101 / 126 / 128 / 178。Linux 仍选中 oo7、smol、zbus、native-tls、openssl 和 openssl-sys。Android 未选中这些依赖。此次仅核对目标依赖，未在 Linux 编译或在 OHOS 发起网络请求。

## 最小复查

在仓库根目录执行以下 PowerShell，按实际位置调整 SDK 目录。[探测与测试脚本](../tools/harmony-check.py) 使用 Python 3.9 以上的标准库。探测只查询已有工具、文件和依赖，`--frozen` 禁止联网获取缺失依赖或改写锁文件。

```powershell
& ./tools/prepare-windows.ps1
$env:PYTHONUTF8 = '1'
python tools/harmony-check.py probe --sdk 'E:/HarmonyOS' --compare
python tools/harmony-check.py test
```

`probe` 可多次指定 `--sdk`。省略时检查 `OHOS_SDK_HOME`、`DEVECO_SDK_HOME` 和 `HARMONYOS_SDK_HOME` 指向的目录。`--compare` 加入 Linux 和 Android 特性树。输出在 `target/harmonyos/probe.json` 与各包的文本文件，记录锁文件摘要、包名数、退出码和命中的桌面依赖。依赖树读取失败或 OHOS、Android 选中待核对的桌面依赖时，先写出整份报告再返回非零。SDK 与工具缺失单列记录，脚本退出码 0 只表示完成了依赖复查。报告内有本机路径，不随应用分发。

已有本机 Node 开发文件时可将上面的 `test` 替换为下列命令。参数指向包含 `include/node/node_api.h` 和对应架构导入库的目录。本次使用本机已有的 node-gyp 缓存，目录版本 32.3.3，头文件标记为 Node 20.18.1，宿主为 Node 24.19.0 x64。脚本不下载依赖，也不自动选择其他缓存。

```powershell
python tools/harmony-check.py test --node-dev "$env:LOCALAPPDATA/node-gyp/Cache/32.3.3"
dumpbin /exports target/harmonyos/slh.dll
dumpbin /dependents target/harmonyos/slh.node
```

如 Cargo 返回 101 且错误明确提示缺少本地缓存，可在有网络时对相应包和目标补齐锁定的依赖，再运行离线探测。

```sh
cargo tree --locked -p simple_live_ffi --target aarch64-unknown-linux-ohos -e features
```

`test` 只运行宿主 Debug。它从锁定且已缓存的 Cargo 依赖生成原有移动绑定和同批 rlib，通过 Cargo JSON 产物清单传给 rustc，在 `target/harmonyos/` 构建试验动态库和 C 测试程序。未增加 Cargo 工作区或锁文件，未修改现有平台的条件编译。此阶段复用整个宿主 FFI，包含 UniFFI 的符号，尚需测量分离后目标库的体积。

## H1 宿主契约

[bridge.h](../apps/harmonyos/bridge.h) 声明六个入口。[实现](../apps/harmonyos/bridge.rs) 直接调用 `simple_live_ffi::core_api_version`、`simple_live_ffi::contract_sample`、`SiteRequest::cancel` 和 `simple_live_danmaku::sample_message`。不连接站点、不访问账号、不向页面输出媒体地址。

两个版本号目前均为 1，可独立演进。查询返回无符号 32 位整数，无需打开房间，达到会话上限时也可查询。

| C 接口 | 桌面 Node-API | 含义与使用位置 |
| --- | --- | --- |
| `slh_abi_version()` | `version()` | Harmony 桥的二进制布局版本。校验 `slh_open` 的首个参数和 `SlhBatch.abi_version`，当前为 `SLH_ABI_V1`。 |
| `slh_core_api_version()` | `coreApiVersion()` | 共享 Rust 核心的接口版本。宿主脚本用同一批生成的 UniFFI Python 绑定读取 `core_api_version()`，分别核对 C 和 Node-API 的结果。 |

1. 先核对 `slh_abi_version()` 等于 1。用 `slh_open` 传入 UTF-8 房间号 `123`。本接口只接受此离线房间，最多同时保留 32 个会话。原生层保管 64 位句柄，不把它转换成 JS 浮点数。
2. `SlhBatch` 为 24 字节，`SlhRow` 为 16 字节，两者均按 4 字节对齐。将头部各字段初始化为零，设置 `abi_version` 和 `stride`。用零容量调用 `slh_read`，收到 `SLH_CAPACITY` 后，按 `count × stride` 与 `text_bytes` 分配两段独占的缓冲区，设置各自容量再读取。长度单位全部为字节，文本按偏移与长度解码。容量不足时不写部分行或截断文本。
3. `SLH_ROOM` 返回站点、房间号、标题和两档模拟清晰度。标题行的 `value` 为开播标志。两档画质仅供测试选择器。基础消息 `SLH_MESSAGES` 含组合字符、中文和 Emoji。回放 `SLH_REPLAY` 使用固定种子 42 和序号 0 到 63。消息行的 `value` 为 ARGB。读取固定快照不推进游标。
4. `slh_cancel` 使现有任务失效。旧任务提交结果前再次在锁内检查句柄和取消状态。`slh_close` 取消并移除句柄，重复关闭安全，已发出的编号不复用。调用方必须保证缓冲区在本次同步读取返回前有效，即使另一线程已执行关闭。没有跨调用保存外部指针或注册 ArkTS 回调。

| 检查 | 宿主结果 |
| --- | --- |
| [C11 调用测试](../apps/harmonyos/check.c) | 100 次创建、查询、重复取消与重复关闭通过。覆盖版本和步长不符、短头、空指针、未知枚举、错误 UTF-8、超长输入、容量差一个字节和关闭后访问。 |
| [Rust 测试](../apps/harmonyos/tests.rs) | 3 项通过。阻塞旧线程直至取消或关闭，核对新请求不受影响、旧结果无法提交、最后引用归还。另测配额耗尽、文本字节边界与异常隔离。 |
| 独立对照 | 通过生成的 Python 绑定调用同一批 UniFFI 产物，与 C ABI 逐条核对 2 条基础消息和 64 条回放消息的 UTF-8 正文、颜色、位置，全部一致。 |
| 符号与 ABI | Windows x64 六个 `slh_` 导出和 C/Rust 布局断言已验证。C、Node-API 与同批 UniFFI 的核心接口版本均为 2，独立的桥 ABI 和消息格式保持 V1。未验证 ARM64 目标的布局、加载、调用和释放。 |

### 桌面 Node-API 异步检查

[host_node.c](../apps/harmonyos/host_node.c) 通过 Node-API 8 导出 `version`、`coreApiVersion`、`open`、`read`、`cancel`、`close`。打开后返回[带原生类型标记的对象](https://nodejs.org/api/n-api.html#napi_type_tag_object)，不向 JS 暴露数值句柄。工作线程只调用 C ABI。每个会话最多有一个未完成的读取，全模块最多保留 32 个工作项。完成时一次交付一个独立的 `ArrayBuffer`，其中顺序存放 V1 批头、有效行和 UTF-8 文本。调用方按小端读取，关闭后仍可读取已交付的副本。

非法输入、配额耗尽或使用已失效的会话会同步抛出 C 错误码。已排队的 `read` 返回 Promise。取消或关闭时尝试[取消排队的工作](https://nodejs.org/api/n-api.html#napi_cancel_async_work)，并立即以 `SLH_CANCELLED` 或 `SLH_CLOSED` 拒绝未完成的 Promise。已开始的原生任务可能继续到下一处取消检查。迟到的完成通知只清理工作项和原生引用。此行为仍需对照鸿蒙 SDK 测试。

[check-node.cjs](../apps/harmonyos/check-node.cjs) 在默认线程池和 `UV_THREADPOOL_SIZE=1` 下分别通过以下检查。

- 核对 ABI 版本、房间、两档模拟画质和 66 条消息。复用同批 UniFFI 生成的对照数据，按字节检查每行的边界、UTF-8、位置、颜色及整批长度。
- 拒绝伪造对象、超长文本和非整数查询。验证同会话并发读取的忙状态。循环 100 次，在发起异步查询后立即取消或关闭，再打开新会话，确认旧请求只返回对应的错误，新结果始终与预期一致。
- 让持有全部 32 个会话的 Node Worker 自然退出，再对另一个 Worker 执行强制终止。两轮都能在主线程重新打开 32 个会话、并发读取、拒绝第 33 个会话并全部关闭。此检查没有模拟 ArkTS 页面或设备进程销毁。

增加核心版本查询前，Windows Debug 产物 `slh.dll` 为 18,008,576 字节，包含宿主 UniFFI 符号。桌面扩展 `slh.node` 为 115,712 字节，直接依赖 `slh.dll`、`node.exe` 和 `KERNEL32.dll`。这组数据只用于复现实验，无法推算鸿蒙包体或目标链接依赖。

## H0 尚需验证

1. 在具备目标标准库与匹配 Native SDK 的环境记录 SDK 版本、API、sysroot、Clang、归档工具和链接器。执行目标编译与普通 Linux 桌面回归，验证 OHOS 专用的斗鱼拒绝直连测试。
2. 依次检查离线模块、网络与 TLS、站点和聊天、SQLite、局域网和凭据。记录每个失败模块和原生依赖。链接目标静态库与 Node-API 共享库后检查机器类型、导出符号、系统依赖和产物大小。
3. 构建并安装隔离的原生调试应用，在真机上由 ArkTS 调用 Node-API，分别读取桥 ABI 和共享核心 API 版本。记录机型和系统版本。随后再验证房间、两档清晰度、64 条混合字符消息、取消与重复释放。
