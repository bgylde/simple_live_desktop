package org.simplelive.tv

import android.app.Activity
import android.content.SharedPreferences
import androidx.activity.ComponentActivity
import org.simplelive.android.notice
import org.simplelive.bridge.Library
import org.simplelive.danmaku.DanmakuStyle
import org.simplelive.danmaku.overlayFpsOptions
import org.simplelive.danmaku.validPatterns
import org.simplelive.player.Backend
import org.simplelive.player.BufferProfile

/** 只存用户手选且已出画的站点档位编号，不存房间、线路或播放票据。 */
internal class QualityMemory(private val data: SharedPreferences) {
    var enabled: Boolean
        get() = data.getBoolean("rememberQuality", false)
        set(value) {
            val edit = data.edit().putBoolean("rememberQuality", value)
            if (!value) sites.keys.forEach { edit.remove("quality.$it") }
            edit.apply()
        }

    fun read(site: String): String? =
        if (enabled && site in sites) data.getString("quality.$site", null) else null

    fun remember(site: String, id: String) {
        if (enabled && site in sites && id.matches(Regex("[A-Za-z0-9_.-]{1,48}"))) {
            data.edit().putString("quality.$site", id).apply()
        }
    }
}

internal class ChoiceSpec(
    val title: String,
    val subtitle: String? = null,
    val labels: List<String>,
    val selected: Int,
    val onPick: (Int) -> Unit,
)

internal class PlaybackOption(
    val title: String,
    val value: String?,
    val isSwitch: Boolean = false,
    val checked: Boolean = false,
    val hasSubmenu: Boolean = false,
    val choiceSpec: ChoiceSpec? = null,
    val select: () -> Unit,
) {
    val label get() = if (value == null) title else "$title　$value"
}

internal class Preferences(
    private val host: Activity,
    private val library: Library,
    private val data: SharedPreferences = host.getSharedPreferences("tv", Activity.MODE_PRIVATE),
) {
    private val phone = PhoneConfigImport(host, data)

    fun registerConfigPicker(owner: ComponentActivity) = phone.register(owner)
    fun stopConfigPreview() = phone.stop()

    private fun editOption(write: () -> Unit) {
        if (!PhoneConfigStore.tryEdit(write)) host.notice("偏好正在保存，请稍后重试")
    }

    val quality = QualityMemory(data)
    var site: String
        get() = data.getString("site", null)?.takeIf { it in sites } ?: sites.keys.first()
        set(value) { data.edit().putString("site", value).apply() }

    private fun flag(key: String, default: Boolean = false) = data.getBoolean(key, default)
    private fun toggle(key: String, default: Boolean = false) {
        editOption { data.edit().putBoolean(key, !flag(key, default)).apply() }
    }
    private fun number(key: String, default: Int) = data.getInt(key, default)
    private fun words(key: String) = data.getStringSet(key, emptySet()).orEmpty().sorted()

    val doubleBack get() = flag("doubleBack")
    val autoSwitchOnOffline get() = flag("autoSwitchOnOffline")
    val autoSwitchInterval get() = number("autoSwitchInterval", 0)
    val enabled get() = flag("enabled", true)
    val adaptiveOverlay get() = flag("adaptiveOverlay", true)
    private val overlayFps get() = number("fps", DanmakuStyle.FPS_AUTO).coerceAtLeast(DanmakuStyle.FPS_AUTO)
    val backend get() = when {
        flag("rustFlv") -> Backend.RUST_FLV
        // 仅未选过播放器时使用新默认值，保留用户手选 Media3 写入的 false。
        flag("codec", true) -> Backend.MEDIA_CODEC
        else -> Backend.MEDIA3
    }
    // 仅本次 Activity 有效，切换后端后需重新选择。不得从旧设置或外部 Intent 恢复。
    var allowHevcSoftware = false
        private set
    val rate get() = number("rate", 5)
    val bufferProfile get() = BufferProfile.entries.firstOrNull {
        it.name == data.getString("bufferProfile", null)
    } ?: BufferProfile.BALANCED

    fun toggleDanmaku() = toggle("enabled", true)
    fun style(blocked: List<String>) = DanmakuStyle(
        enabled, number("size", 20).toFloat(), number("speed", 100) / 100f,
        number("area", 50) / 100f, number("opacity", 85) / 100f,
        overlayFps, blocked, words("patterns"), flag("colored", true),
        blockEmotes = flag("blockEmotes", false),
    )

    fun menu(
        demo: Boolean = false,
        dialogs: TvDialogs = TvDialogs(host),
        includeMigration: Boolean = false,
        parent: (() -> Unit)? = null,
        changed: () -> Unit = {},
    ) {
        var focus = 0
        fun open() {
            val items = playbackOptions(dialogs, demo, includeMigration, ::open, changed = changed)
            val choices = items.map { opt ->
                ChoiceItem(
                    title = opt.title,
                    value = opt.value,
                )
            }
            dialogs.pickChoices(
                title = "播放与弹幕",
                items = choices,
                selectedIndex = focus,
                dockEnd = true,
            ) {
                focus = it
                items[it].select()
            }
            parent?.let(dialogs::restoreOnCancel)
        }
        open()
    }

    /** 主设置页、快捷抽屉与独立菜单共用同一组选项。 */
    fun playbackOptions(
        dialogs: TvDialogs,
        demo: Boolean = false,
        includeMigration: Boolean = false,
        onCancel: () -> Unit = {},
        pending: () -> () -> Boolean = dialogs::pending,
        onModalDismiss: () -> Unit = {},
        changed: () -> Unit,
    ): List<PlaybackOption> {
        val items = mutableListOf<PlaybackOption>()
        fun choices(title: String, labels: List<String>, selected: Int, subtitle: String? = null, save: (Int) -> Unit) {
            dialogs.pick(title, labels, selected, dockEnd = true, subtitle = subtitle, choose = save)
            dialogs.restoreOnCancel(onCancel)
        }
        fun option(
            name: String,
            value: String? = null,
            isSwitch: Boolean = false,
            checked: Boolean = false,
            hasSubmenu: Boolean = false,
            choiceSpec: ChoiceSpec? = null,
            action: () -> Unit,
        ) {
            items.add(PlaybackOption(name, value, isSwitch, checked, hasSubmenu, choiceSpec, action))
        }
        fun selector(title: String, key: String, values: List<Int>, default: Int, suffix: String) {
            val now = number(key, default)
            val labels = values.map { "$it$suffix" }
            val selected = values.indexOf(now)
            val apply: (Int) -> Unit = { idx ->
                editOption { data.edit().putInt(key, values[idx]).apply() }
                changed()
            }
            val spec = ChoiceSpec(title, null, labels, selected, apply)
            option(title, "$now$suffix", hasSubmenu = true, choiceSpec = spec) {
                choices(title, labels, selected, save = apply)
            }
        }
        fun switch(name: String, key: String, default: Boolean = false) {
            val on = flag(key, default)
            option(name, if (on) "开" else "关", isSwitch = true, checked = on) {
                toggle(key, default)
                changed()
            }
        }
        switch("显示弹幕", "enabled", true)
        val players = buildList {
            add(Backend.MEDIA3 to "Media3")
            add(Backend.MEDIA_CODEC to "MediaCodec · AVC/AAC FLV（默认）")
            add(Backend.RUST_FLV to "Rust FLV + MediaCodec · AVC/HEVC")
        }
        val selected = players.indexOfFirst { it.first == backend }
        val applyPlayer: (Int) -> Unit = { idx ->
            val next = players[idx].first
            if (next != backend) {
                allowHevcSoftware = false
            }
            data.edit().putBoolean("codec", next == Backend.MEDIA_CODEC)
                .putBoolean("rustFlv", next == Backend.RUST_FLV).apply()
            changed()
        }
        val playerSpec = ChoiceSpec("播放器", "切换后若当前正在直播将重新连接", players.map { it.second }, selected, applyPlayer)
        option("播放器", players[selected].second.substringBefore(" ·"), hasSubmenu = true, choiceSpec = playerSpec) {
            choices("播放器", playerSpec.labels, selected, playerSpec.subtitle, save = applyPlayer)
        }
        if (backend != Backend.MEDIA3) {
            val profiles = listOf(
                BufferProfile.LOW_LATENCY to "低延迟",
                BufferProfile.BALANCED to "均衡",
                BufferProfile.STABLE to "稳定",
            )
            val current = profiles.indexOfFirst { it.first == bufferProfile }
            val labels = profiles.map { (profile, name) -> "$name　上限 ${profile.capacityMs} 毫秒" }
            val applyBuffer: (Int) -> Unit = { idx ->
                data.edit().putString("bufferProfile", profiles[idx].first.name).apply()
                changed()
            }
            val bufferSpec = ChoiceSpec("FLV 缓冲", "仅对 MediaCodec 和 Rust FLV 生效", labels, current, applyBuffer)
            option("FLV 缓冲", profiles[current].second, hasSubmenu = true, choiceSpec = bufferSpec) {
                choices("FLV 缓冲", labels, current, bufferSpec.subtitle, save = applyBuffer)
            }
        }
        if (backend == Backend.RUST_FLV && android.os.Build.VERSION.SDK_INT >= 29) {
            fun setAllowed(value: Boolean) {
                allowHevcSoftware = value
                changed()
            }
            option("HEVC 软件解码回退", if (allowHevcSoftware) "开" else "关", isSwitch = true, checked = allowHevcSoftware) {
                if (allowHevcSoftware) {
                    setAllowed(false)
                } else {
                    dialogs.confirm(
                        title = "允许 HEVC 软件解码回退？",
                        message = "硬件优先。仅限 8 位、最高 720p 和 30 帧，可能增加发热与功耗。仅对 Rust FLV 直播生效，设备严重过热时停止软件解码。\n\n退出应用或切换播放器后重置。",
                        positiveText = "本次允许",
                        negativeText = "取消",
                        tone = TvConfirmModal.Tone.WARNING,
                        onPositive = { setAllowed(true) },
                        onDismiss = onModalDismiss,
                    )
                    dialogs.restoreOnCancel(onCancel)
                }
            }
        }
        option("按站点记住手选画质", if (quality.enabled) "开" else "关", isSwitch = true, checked = quality.enabled) {
            quality.enabled = !quality.enabled
            host.notice(if (quality.enabled) "下次手选画质后生效" else "已清除记住的画质")
            changed()
        }
        if (demo) selector("模拟消息", "rate", listOf(0, 5, 20, 50, 100, 200, 1000), 5, " 条/秒")
        fun mapped(field: PhoneOption) = selector(field.title, field.key, field.choices, field.default, field.suffix)
        mapped(PhoneOption.SIZE)
        selector("弹幕速度", "speed", listOf(50, 75, 100, 125, 150, 200), 100, "%")
        mapped(PhoneOption.AREA)
        mapped(PhoneOption.OPACITY)
        val fps = overlayFps
        val rates = overlayFpsOptions(host.window.decorView.display, fps)
        val fpsApply: (Int) -> Unit = { idx ->
            editOption { data.edit().putInt("fps", rates[idx].fps).apply() }
            changed()
        }
        val fpsSpec = ChoiceSpec(
            "弹幕刷新率",
            "调整后左侧弹幕会立即按新帧率绘制",
            rates.map { it.label },
            rates.indexOfFirst { it.fps == fps },
            fpsApply,
        )
        option("弹幕刷新率", if (fps == DanmakuStyle.FPS_AUTO) "自动" else "$fps FPS", hasSubmenu = true, choiceSpec = fpsSpec) {
            choices("弹幕刷新率", fpsSpec.labels, fpsSpec.selected, fpsSpec.subtitle, save = fpsApply)
        }
        switch("彩色弹幕", "colored", true)
        switch("屏蔽图片表情", "blockEmotes", false)
        if (!demo) switch("弹幕自适应节能", "adaptiveOverlay", true)
        option("编辑屏蔽词", hasSubmenu = true) {
            val current = pending()
            library.run({ it.keywords() }) {
                if (current()) edit(dialogs, it, false, changed, onCancel, onModalDismiss)
            }
        }
        option("编辑正则表达式", hasSubmenu = true) { edit(dialogs, words("patterns"), true, changed, onCancel, onModalDismiss) }
        switch("双击返回退出直播间", "doubleBack")
        switch("下播后自动换台", "autoSwitchOnOffline")
        selector("定时自动换台", "autoSwitchInterval", listOf(0, 5, 10, 15, 30, 60), 0, " 分钟")
        if (includeMigration) {
            option("从旧版手机配置导入弹幕偏好", hasSubmenu = true, action = phone::choose)
            option("撤销上次偏好导入", hasSubmenu = true) { phone.preview(null) }
        }
        return items
    }

    private fun edit(
        dialogs: TvDialogs,
        current: List<String>,
        regex: Boolean,
        changed: () -> Unit,
        parent: () -> Unit,
        onModalDismiss: () -> Unit,
    ) {
        val modal = TvKeywordEditorModal(
            host = host,
            title = if (regex) "正则表达式" else "普通屏蔽词",
            initial = current,
            regex = regex,
        ) { rawValues, done ->
            val values = rawValues.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
            library.run({
                if (regex) validPatterns(values)
                else {
                    it.saveKeywords(org.json.JSONArray(values).toString().toByteArray())
                    true
                }
            }) { ok ->
                if (ok) {
                    if (regex) data.edit().putStringSet("patterns", values.toSet()).apply()
                    else (host as? MainActivity)?.webDavAutoSync?.scheduleAfterChange()
                    changed()
                    done(true, null)
                } else {
                    val msg = "正则表达式无效或超出限制，保留原设置"
                    host.notice(msg)
                    done(false, msg)
                }
            }
        }
        dialogs.show(modal, onDismiss = onModalDismiss)
        dialogs.restoreOnCancel(parent)
    }
}
