package org.simplelive.mobile

import android.content.Context
import android.content.SharedPreferences
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import org.simplelive.android.RoomLoad
import org.simplelive.player.Backend
import org.simplelive.player.BufferProfile
import uniffi.simple_live_ffi.RoomEntry
import uniffi.simple_live_ffi.lowerPlaybackQuality
import kotlin.math.roundToInt

internal enum class VideoScale(val label: String) {
    FIT("适应"), STRETCH("拉伸"), FILL("铺满"), WIDE("16:9"), CLASSIC("4:3")
}

internal enum class FullscreenDirection(val label: String) {
    AUTO("自动（跟随视频）"), LANDSCAPE("始终横屏"), PORTRAIT("始终竖屏");

    // AUTO 也表示暂不请求旋转。布局占位用的 16:9 不能参与方向判断。
    fun resolve(aspect: Float): FullscreenDirection = when {
        this != AUTO -> this
        !aspect.isFinite() || aspect <= 0f || aspect == 1f -> AUTO
        aspect < 1f -> PORTRAIT
        else -> LANDSCAPE
    }
}

internal enum class DefaultWatchMode(val label: String) {
    STANDARD("标准分栏"), PORTRAIT("竖屏全屏")
}

internal enum class AutoSwitchInterval(val label: String, val minutes: Int) {
    OFF("关闭", 0), M5("5 分钟", 5), M10("10 分钟", 10), M15("15 分钟", 15), M30("30 分钟", 30)
}

internal enum class PortraitMessages(val label: String) {
    CHAT("聊天列表"), SCROLL("滚动弹幕"), OFF("关闭")
}

internal val portraitScales = listOf(VideoScale.FILL, VideoScale.FIT)

internal enum class StartingQuality(val label: String) {
    LOW("最低"), MEDIUM("中等"), HIGH("最高");

    fun choose(entry: RoomEntry): String? {
        val ids = entry.qualities.map { it.id }
        if (ids.size !in 2..32) return null
        // 站点可能按协议而非画质排序。只使用 Rust 能确认的高低关系，未知菜单保持原档。
        val lower = ids.associateWith { lowerPlaybackQuality(entry.room.site, it, ids) }
        val highest = ids.singleOrNull { it !in lower.values } ?: return null
        val ordered = generateSequence(highest) { lower[it] }.take(ids.size).toList()
        if (ordered.size != ids.size) return null
        return when (this) {
            HIGH -> ordered.first()
            MEDIUM -> ordered[ordered.size / 2]
            LOW -> ordered.last()
        }
    }
}

private inline fun <reified T : Enum<T>> SharedPreferences.readChoice(key: String, default: T): T {
    val value = getString(key, null)
    return enumValues<T>().firstOrNull { it.name == value } ?: default
}

internal data class ChatAppearance(val size: Int, val gap: Int, val bubbles: Boolean)

/** 我的、直播间共用 watch 偏好。只在进房时读取播放器参数，聊天和画面比例可当场调整。 */
internal class WatchOptions(context: Context) {
    private val store = context.getSharedPreferences("watch", Context.MODE_PRIVATE)
    private val network = context.getSystemService(ConnectivityManager::class.java)
    var backend by mutableStateOf(store.readChoice("backend", Backend.MEDIA3))
        private set
    var buffer by mutableStateOf(store.readChoice("buffer", BufferProfile.BALANCED))
        private set
    var software by mutableStateOf(store.getBoolean("allowHevcSoftware", false))
        private set
    var scale by mutableStateOf(store.readChoice("scale", VideoScale.FIT))
        private set
    var quality by mutableStateOf(store.readChoice("quality", StartingQuality.MEDIUM))
        private set
    var mobileQuality by mutableStateOf(store.readChoice("mobileQuality", StartingQuality.MEDIUM))
        private set
    var autoListen by mutableStateOf(store.getBoolean("autoListen", false))
        private set
    var autoFullscreen by mutableStateOf(store.getBoolean("autoFullscreen", false))
        private set
    var defaultWatchMode by mutableStateOf(store.readChoice("defaultWatchMode", DefaultWatchMode.STANDARD))
        private set
    var autoPipOnExit by mutableStateOf(store.getBoolean("autoPipOnExit", false))
        private set
    var autoSwitchOnOffline by mutableStateOf(store.getBoolean("autoSwitchOnOffline", false))
        private set
    var autoSwitchInterval by mutableStateOf(store.readChoice("autoSwitchInterval", AutoSwitchInterval.OFF))
        private set
    var direction by mutableStateOf(store.readChoice("fullscreenDirection", FullscreenDirection.AUTO))
        private set
    var portraitMessages by mutableStateOf(store.readChoice("portraitMessages", PortraitMessages.CHAT))
        private set
    var portraitScale by mutableStateOf(store.readChoice("portraitScale", VideoScale.FILL)
        .takeIf { it in portraitScales } ?: VideoScale.FILL)
        private set
    var doubleTapPause by mutableStateOf(store.getBoolean("doubleTapPause", false))
        private set
    var hidePipDanmaku by mutableStateOf(store.getBoolean("hidePipDanmaku", true))
        private set
    var showPlayerSc by mutableStateOf(store.getBoolean("showPlayerSc", true))
        private set
    var autoTimer by mutableStateOf(store.getBoolean("autoTimer", false))
        private set
    var timerMinutes by mutableIntStateOf(store.getInt("timerMinutes", 60).coerceIn(1, 1439))
        private set
    var chat by mutableStateOf(ChatAppearance(
        store.getInt("chatSize", 14).coerceIn(8, 36),
        store.getInt("chatGap", 4).coerceIn(0, 12),
        store.getBoolean("chatBubbles", false),
    ))
        private set

    fun opening(): RoomLoad.Open {
        val standard = quality
        val cellular = mobileQuality
        return RoomLoad.Open { entry ->
            val data = runCatching {
                network.getNetworkCapabilities(network.activeNetwork)
                    ?.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)
            }.getOrNull() == true
            (if (data) cellular else standard).choose(entry)
        }
    }

    fun usePortraitScale(value: VideoScale) {
        portraitScale = value
        store.edit().putString("portraitScale", value.name).apply()
    }

    fun usePortraitMessages(value: PortraitMessages) {
        portraitMessages = value
        store.edit().putString("portraitMessages", value.name).apply()
    }

    fun useScale(value: VideoScale) {
        scale = value
        store.edit().putString("scale", value.name).apply()
    }

    @Composable
    fun ChatControls() {
        @Composable fun number(title: String, key: String, value: () -> Int, range: IntRange, change: (Int) -> Unit) {
            Column(Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
                Row {
                    Text(title, Modifier.weight(1f))
                    Text(value().toString(), color = MaterialTheme.colorScheme.primary)
                }
                Slider(value().toFloat(), { change(it.roundToInt()) },
                    valueRange = range.first.toFloat()..range.last.toFloat(),
                    steps = range.last - range.first - 1,
                    onValueChangeFinished = { store.edit().putInt(key, value()).apply() })
            }
        }
        number("文字大小", "chatSize", { chat.size }, 8..36) { chat = chat.copy(size = it) }
        number("上下间隔", "chatGap", { chat.gap }, 0..12) { chat = chat.copy(gap = it) }
        toggle("气泡样式", chat.bubbles, "chatBubbles") { chat = chat.copy(bubbles = it) }
        toggle("全屏显示 SC", showPlayerSc, "showPlayerSc") { showPlayerSc = it }
    }

    @Composable
    fun PlayerControls() {
        OptionGroup("播放器") {
            choice("播放内核", backend, "backend", mapOf(
                Backend.MEDIA3 to "Media3",
                Backend.MEDIA_CODEC to "MediaCodec",
                Backend.RUST_FLV to "RustFLV",
            )) { backend = it }
            if (backend != Backend.MEDIA3) {
                choice("FLV 缓冲", buffer, "buffer", mapOf(
                    BufferProfile.LOW_LATENCY to "低延迟",
                    BufferProfile.BALANCED to "均衡",
                    BufferProfile.STABLE to "流畅优先",
                )) { buffer = it }
                if (backend == Backend.RUST_FLV) {
                    toggle("允许 HEVC 软解回退", software, "allowHevcSoftware",
                        "仅对满足软解条件的低分辨率直播生效，可能增加耗电。") { software = it }
                }
                Text("HLS 使用 Media3，FLV 不兼容时自动尝试其他播放方式。",
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
            }
            choice("画面尺寸", scale, "scale", VideoScale.entries.associateWith { it.label }) { scale = it }
            toggle("进入后台自动暂停", !autoListen, "autoListen",
                "关闭后自动开启后台听直播，显示媒体通知并继续消耗流量。", reversed = true) { autoListen = !it }
        }
        OptionGroup("直播间") {
            choice("默认观看方式", defaultWatchMode, "defaultWatchMode",
                DefaultWatchMode.entries.associateWith { it.label }) { defaultWatchMode = it }
            toggle("进入直播间自动全屏", autoFullscreen, "autoFullscreen") { autoFullscreen = it }
            choice("全屏方向", direction, "fullscreenDirection",
                FullscreenDirection.entries.associateWith { it.label }) { direction = it }
            choice("竖屏全屏消息样式", portraitMessages, "portraitMessages",
                PortraitMessages.entries.associateWith { it.label }) { portraitMessages = it }
            choice("竖屏全屏画面比例", portraitScale, "portraitScale",
                portraitScales.associateWith { it.label }) { portraitScale = it }
            toggle("退出直播间自动小窗播放", autoPipOnExit, "autoPipOnExit",
                "播放中按返回或切回桌面时自动进入画中画小窗。") { autoPipOnExit = it }
            toggle("下播后自动换台", autoSwitchOnOffline, "autoSwitchOnOffline",
                "确认当前主播已下播时，自动切至下一个在播关注。") { autoSwitchOnOffline = it }
            choice("定时自动换台", autoSwitchInterval, "autoSwitchInterval",
                AutoSwitchInterval.entries.associateWith { it.label }) { autoSwitchInterval = it }
            toggle("双击暂停或继续", doubleTapPause, "doubleTapPause", "关闭时双击画面切换全屏。") { doubleTapPause = it }
            toggle("进入小窗隐藏弹幕", hidePipDanmaku, "hidePipDanmaku") { hidePipDanmaku = it }
        }
        OptionGroup("清晰度") {
            val levels = StartingQuality.entries.associateWith { it.label }
            choice("默认清晰度", quality, "quality", levels) { quality = it }
            choice("数据网络清晰度", mobileQuality, "mobileQuality", levels) { mobileQuality = it }
            Text("仅从站点提供的清晰度中选择。无法判断高低时沿用站点默认档，可在直播间手动切换。",
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
        }
        OptionGroup("聊天区") { ChatControls() }
    }

    @Composable
    fun TimerControls() {
        var editing by remember { mutableStateOf(false) }
        OptionGroup("从进入直播间开始倒计时") {
            toggle("启用定时关闭", autoTimer, "autoTimer") { autoTimer = it }
            if (autoTimer) {
                OptionRow("自动关闭时间", "${timerMinutes / 60} 小时 ${timerMinutes % 60} 分钟") { editing = true }
                if (editing) DurationDialog(timerMinutes, { editing = false }) {
                    timerMinutes = it
                    store.edit().putInt("timerMinutes", it).apply()
                    editing = false
                }
            }
        }
    }

    @Composable
    private fun toggle(title: String, value: Boolean, key: String, note: String? = null,
                       reversed: Boolean = false, change: (Boolean) -> Unit) {
        ListItem(headlineContent = { Text(title) },
            supportingContent = note?.let { { Text(it) } },
            trailingContent = { Switch(checked = value, onCheckedChange = null) },
            colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
            modifier = Modifier.toggleable(value, role = Role.Switch) {
                change(it)
                store.edit().putBoolean(key, if (reversed) !it else it).apply()
            })
    }

    @Composable
    private fun <T : Enum<T>> choice(title: String, value: T, key: String, labels: Map<T, String>, change: (T) -> Unit) {
        var expanded by remember { mutableStateOf(false) }
        OptionRow(title, labels.getValue(value)) { expanded = true }
        if (expanded) {
            AlertDialog(onDismissRequest = { expanded = false }, title = { Text(title) },
                text = {
                    Column(Modifier.verticalScroll(rememberScrollState())) {
                        labels.forEach { (option, label) ->
                            Row(Modifier.fillMaxWidth().clickable {
                                change(option)
                                store.edit().putString(key, option.name).apply()
                                expanded = false
                            }.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                                RadioButton(selected = option == value, onClick = null)
                                Spacer(Modifier.width(14.dp))
                                Text(label)
                            }
                        }
                    }
                },
                confirmButton = { TextButton(onClick = { expanded = false }) { Text("取消") } })
        }
    }
}

@Composable
internal fun DurationDialog(initial: Int, dismiss: () -> Unit, save: (Int) -> Unit) {
    var value by remember { mutableStateOf(initial.toString()) }
    val valid = (value.toIntOrNull() ?: 0) in 1..1439
    AlertDialog(onDismissRequest = dismiss, title = { Text("定时关闭") },
        text = {
            OutlinedTextField(value, { if (it.length <= 4 && it.all(Char::isDigit)) value = it },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                label = { Text("分钟") }, supportingText = { Text("可设置 1 至 1439 分钟") },
                isError = !valid, singleLine = true)
        },
        dismissButton = { TextButton(onClick = dismiss) { Text("取消") } },
        confirmButton = { TextButton(enabled = valid, onClick = { save(value.toInt()) }) { Text("确定") } })
}

@Composable
internal fun OptionGroup(title: String, content: @Composable ColumnScope.() -> Unit) {
    Text(title, color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.titleSmall,
        modifier = Modifier.padding(start = 12.dp, bottom = 8.dp, top = 14.dp))
    Surface(shape = MaterialTheme.shapes.large, color = MaterialTheme.colorScheme.surfaceContainerLow) {
        Column(Modifier.fillMaxWidth(), content = content)
    }
}

@Composable
internal fun OptionRow(title: String, label: String = "", action: () -> Unit) {
    ListItem(headlineContent = { Text(title) },
        trailingContent = { Text(label, color = MaterialTheme.colorScheme.primary) },
        colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
        modifier = Modifier.clickable(onClick = action))
}

@Composable
internal fun AutoExitSettings(app: MobileApp, back: () -> Unit) {
    WatchSettingsPage("定时关闭设置", app, back) { TimerControls() }
}

@Composable
internal fun PlaybackSettings(app: MobileApp, back: () -> Unit) {
    WatchSettingsPage("直播间设置", app, back) { PlayerControls() }
}

@Composable
private fun WatchSettingsPage(title: String, app: MobileApp, back: () -> Unit, content: @Composable WatchOptions.() -> Unit) {
    val options = remember(app) { WatchOptions(app) }
    SettingsPage(title, back) { options.content() }
}
