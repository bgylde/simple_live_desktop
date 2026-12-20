# 实体设备功率对照

这里记录 P0、P5 和 P10 的 B0～B7 复测方法。当前没有旧版和新版在同一物理设备上的可信功率记录，所有实测功率与百分比均为空。[Android 模拟器实验](android/scenarios.md)只验证输入、代码路径与统计方法。不得把模拟器读数、进程 CPU 时间、短时电池百分比或能耗等级填入瓦数字段。

[汇总脚本](power.py)仅处理本地 JSON，不连接设备、不访问网络，也不控制外接仪器。平均功率由独立测量设备提供，脚本无法证明仪器已校准或负载真实匹配。每份输入只描述一台设备、一种供电与显示条件、一条固定输入和一组构建。切换设备、输入、刷新率、测点或硬解兼容模式时另建记录。

## 生成和复核

在仓库根目录运行。用 Python 3.11 以上版本，以下示例为 PowerShell 7。第二行会生成空白记录。首次创建后在本地副本填写，避免覆盖已有测量。

```powershell
New-Item -ItemType Directory -Force -Path target/power | Out-Null
python -B -X utf8 benchmarks/power.py --template | Out-File -NoClobber -Encoding utf8 target/power/device.json
python -B -X utf8 benchmarks/power.py --input target/power/device.json
python -B -X utf8 benchmarks/test_power.py
```

## 记录一次实验

- `device` 记录物理设备代号、型号、系统、应用 ABI、屏幕分辨率及刷新率。代号由测试者分配，不记录设备序列号、账号或个人信息。`conditions` 固定背光或亮度、动态画面模式、音量、网络和供电方式。使用同一电源并明确测量位置。
- `meter.kind` 取 `external`（外接仪器）或 `calibrated`（经独立校验的测量来源）。`point` 取 `box`（外置盒子输入）或 `device`（整机输入）。填写校准记录代号和当前量程的绝对误差上界 `absolute_error_w`。没有可核查的来源时保留空值。
- `builds.old` 与 `builds.new` 分别记录提交、模式 `release` 或 `optimized` 和依赖清单代号。旧版 TV 的兼容解码模式分开测试。未优化调试构建可用于排错，另存结果。
- `input` 记录自有或获准样本的固定编号、编码、容器、分辨率、帧率及线路代号。线路只用编号，禁止保存媒体直链。用同一来源、同一编码版本、实际选中的系统解码器做对照。可使用[合成矩阵](../docs/android-media-matrix.md)中的同一份输入。
- `runs` 按实际时间排列，每个窗口填写唯一 `run_id`、轮次、场景、热状态起止、整段平均瓦数与独立采样证据编号 `evidence_id`。证据清单和去标识仪器记录保存在本机。每轮每个场景至多一项有效读数。待测留 `unverified`，合格实测填 `verified`。失败填 `failed`，排除填 `excluded`，并填写原因 `interrupted`、`decoder_changed`、`thermal`、`meter_failed`、`different_conditions` 或 `other`，在原始记录旁写明具体原因。不要删除失败轮次。
- `sample` 记录统一预热时长、正式测量时长和组内轮数。汇总按每轮预热至少 180 秒、采样至少 600 秒、每组至少 3 轮检查。各场景交错运行，每轮结束恢复至同一初始热状态。运行时长不够、发热改变档位或系统干扰的窗口应标明并排除。一次正式功率采集期间关闭高开销追踪和无关后台任务。

## 场景

| 编号 | 测量负载 |
| --- | --- |
| B0 | 相同屏幕和供电条件下空闲。场景配置全部留空 |
| B1-video、B1-overlay | 旧 Flutter 版纯播放、旧版同负载弹幕 |
| B2 | 系统参考后端纯播放。格式差异单独记录 |
| B3 | 新版纯播放，关闭互动 |
| B4 | B3 加消息接收、解析、过滤，关闭绘制 |
| B5 | B4 加弹幕排版与绘制 |
| B6 | B5 加聊天列表 |
| B7 | 相对 B5 只改变刷新率、消息密度或绘制后端其中一项 |

除空闲外，填写 `backend`、`decoder`、`decode_mode` 与每秒消息数 `density_per_s`。纯播放密度取 0。存在消息时填写序列编号 `messages`、过滤配置编号 `filter` 和生成种子 `seed`。存在绘制时填写 `renderer` 和 `overlay_fps`，无绘制时两项留空。同轮各窗口使用相同样本的相同区段。弹幕自适应会改变密度和刷新档位，做固定负载对照时需关闭，另存开启后的观察结果。

## 读取结果

每个场景输出有效样本量、算术平均值和极值。没有达到指定轮数时保留空值。`excluded` 按原始行序号列出缺测、失败和排除原因。场景间若无法按轮次配对，或初始热状态、解码路径、互动负载等不匹配，不计算差值。

- `video` 对照 B1-video 和 B3，`overlay` 对照 B1-overlay 和 B5。整机降幅为 `(旧版均值 - 新版均值) / 旧版均值 × 100%`，负数代表功率上升。仅在 B0 也可逐轮配对且测量范围分离时，附加一列以 `旧版均值 - B0 均值` 为分母的增量降幅。
- `delta_w` 一律为候选减基准。`drawing` 计算 B5 减 B4，`interaction` 计算 B6 减 B3，`variant` 计算 B7 减 B5。正数表示增加。
- 按仪器误差扩展各组实测范围。两个范围重叠，或均值的绝对差不超过任一组极差时，标记 `no_clear_difference`（无明确差异），保留瓦数差，百分比留空。这是保守的描述性判断，无法替代测量不确定度评估或显著性检验。

[离线单测](test_power.py)只用合成数字检查计算和异常路径。示例数字不计入任何平台实测结果。
