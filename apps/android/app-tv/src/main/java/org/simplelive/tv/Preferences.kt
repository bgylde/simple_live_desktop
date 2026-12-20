package org.simplelive.tv

import org.simplelive.android.notice

import org.simplelive.bridge.Library

import android.app.Activity
import android.app.AlertDialog
import android.content.SharedPreferences
import android.widget.EditText
import androidx.activity.ComponentActivity
import org.simplelive.danmaku.DanmakuStyle
import org.simplelive.danmaku.availableOverlayFps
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

internal class PlaybackOption(val title: String, val value: String?, val select: () -> Unit) {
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
    val enabled get() = flag("enabled", true)
    val adaptiveOverlay get() = flag("adaptiveOverlay", true)
    private val overlayFps get() = number("fps", DanmakuStyle.FPS_AUTO).coerceAtLeast(DanmakuStyle.FPS_AUTO)
    val backend get() = when {
        BuildConfig.DEBUG && flag("rustFlv") -> Backend.RUST_FLV
        // 仅未选过播放器时使用新默认值，保留用户手选 Media3 写入的 false。
        flag("codec", true) -> Backend.MEDIA_CODEC
        else -> Backend.MEDIA3
    }
    // 仅本次 Activity 有效，切换后端后需重新选择。不得从旧设置或外部 Intent 恢复。
    var allowHevcSoftware = false
        private set
    var allowHevcSampleSoftware = false
        private set
    val rate get() = number("rate", 5)
    val bufferProfile get() = BufferProfile.entries.firstOrNull {
        it.name == data.getString("bufferProfile", null)
    } ?: BufferProfile.BALANCED

    fun toggleDanmaku() = toggle("enabled", true)
    fun style(blocked: List<String>) = DanmakuStyle(
        enabled, number("size", 20).toFloat(), number("speed", 100) / 100f,
        number("area", 50) / 100f, number("opacity", 85) / 100f,
        overlayFps, blocked, words("patterns"), flag("colored", true)
    )

    fun menu(
        demo: Boolean = false, dialogs: TvDialogs = TvDialogs(host), includeMigration: Boolean = false,
        hevcSample: Boolean = false, parent: (() -> Unit)? = null, changed: () -> Unit = {},
    ) {
        var focus = 0
        fun open() {
            val items = playbackOptions(dialogs, demo, includeMigration, hevcSample, ::open, changed = changed)
            dialogs.pick(if (hevcSample) "HEVC 样本 · Rust FLV" else "播放与弹幕", items.map { it.label }) {
                focus = it
                items[it].select()
            }
            if (focus > 0) dialogs.visibleDialog?.listView?.setSelection(focus)
            parent?.let(dialogs::restoreOnCancel)
        }
        open()
    }

    /** 主设置页和观看中的快捷设置使用同一组选项，只有快捷设置需要重开上层窗口。 */
    fun playbackOptions(
        dialogs: TvDialogs, demo: Boolean = false, includeMigration: Boolean = false,
        hevcSample: Boolean = false, onCancel: () -> Unit = {},
        pending: () -> () -> Boolean = dialogs::pending, changed: () -> Unit,
    ): List<PlaybackOption> {
        val items = mutableListOf<PlaybackOption>()
        fun choices(title: String, labels: List<String>, selected: Int, save: (Int) -> Unit) {
            dialogs.pick(title, labels, selected, save)
            dialogs.restoreOnCancel(onCancel)
        }
        fun option(name: String, value: String? = null, action: () -> Unit) {
            items.add(PlaybackOption(name, value, action))
        }
        fun selector(title: String, key: String, values: List<Int>, default: Int, suffix: String) {
            val now = number(key, default)
            option(title, "$now$suffix") {
                choices(title, values.map { "$it$suffix" }, values.indexOf(now)) {
                    editOption { data.edit().putInt(key, values[it]).apply() }
                    changed()
                }
            }
        }
        fun switch(name: String, key: String, default: Boolean = false) {
            option(name, if (flag(key, default)) "开" else "关") {
                toggle(key, default)
                changed()
            }
        }
        switch("显示弹幕", "enabled", true)
        val players = buildList {
            add(Backend.MEDIA3 to "Media3")
            add(Backend.MEDIA_CODEC to "MediaCodec · AVC/AAC FLV（默认）")
            if (BuildConfig.DEBUG) add(Backend.RUST_FLV to "Rust FLV + MediaCodec · 调试")
        }
        val selected = players.indexOfFirst { it.first == backend }
        if (!hevcSample) option("播放器", players[selected].second.substringBefore(" ·")) {
            choices("播放器", players.map { it.second }, selected) {
                val next = players[it].first
                if (next != backend) {
                    allowHevcSoftware = false
                    allowHevcSampleSoftware = false
                }
                data.edit().putBoolean("codec", next == Backend.MEDIA_CODEC)
                    .putBoolean("rustFlv", next == Backend.RUST_FLV).apply()
                changed()
            }
        }
        if (hevcSample || backend != Backend.MEDIA3) {
            val profiles = listOf(
                BufferProfile.LOW_LATENCY to "低延迟",
                BufferProfile.BALANCED to "均衡",
                BufferProfile.STABLE to "稳定",
            )
            val current = profiles.indexOfFirst { it.first == bufferProfile }
            option("FLV 缓冲", profiles[current].second) {
                val labels = profiles.map { (profile, name) -> "$name　上限 ${profile.capacityMs} 毫秒" }
                choices("FLV 缓冲 · 仅对 MediaCodec 和 Rust FLV 生效", labels, current) {
                    data.edit().putString("bufferProfile", profiles[it].first.name).apply()
                    changed()
                }
            }
        }
        if (BuildConfig.DEBUG && (hevcSample ||
            (backend == Backend.RUST_FLV && android.os.Build.VERSION.SDK_INT >= 29))) {
            val label = if (hevcSample) "HEVC 软件解码回退 · 仅本地样本" else "HEVC 软件解码回退"
            val allowed = if (hevcSample) allowHevcSampleSoftware else allowHevcSoftware
            fun setAllowed(value: Boolean) {
                if (hevcSample) allowHevcSampleSoftware = value else allowHevcSoftware = value
                changed()
            }
            option(label, if (allowed) "开" else "关") {
                if (allowed) {
                    setAllowed(false)
                } else {
                    val scope = when {
                        android.os.Build.VERSION.SDK_INT < 29 -> "系统没有温控接口，仅允许内置 HEVC 样本。"
                        hevcSample -> "仅对内置 HEVC 样本生效，设备严重过热时停止软件解码。"
                        else -> "仅对 Rust FLV 直播生效，设备严重过热时停止软件解码。"
                    }
                    dialogs.show(AlertDialog.Builder(host).setTitle("允许 HEVC 软件解码回退？")
                        .setMessage("硬件优先。仅限 8 位、最高 720p 和 30 帧，可能增加发热与功耗。$scope\n\n退出应用或切换播放器后重置。")
                        .setNegativeButton("取消") { dialog, _ -> dialog.cancel() }
                        .setPositiveButton("本次允许") { _, _ -> setAllowed(true) })
                    dialogs.restoreOnCancel(onCancel)
                    dialogs.visibleDialog?.getButton(AlertDialog.BUTTON_NEGATIVE)?.requestFocus()
                }
            }
        }
        option("按站点记住手选画质", if (quality.enabled) "开" else "关") {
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
        option("弹幕刷新率", if (fps == DanmakuStyle.FPS_AUTO) "自动" else "$fps FPS") {
            val fixed = availableOverlayFps(host.window.decorView.display)
            // 更换显示器后保留已选档位，实际绘制由画布按当前屏幕限制。
            val rates = (fixed + fps + DanmakuStyle.FPS_AUTO).distinct().sorted()
            val labels = rates.map {
                when {
                    it == DanmakuStyle.FPS_AUTO -> "自动 · 跟随屏幕刷新率"
                    it !in fixed -> "$it FPS（受当前屏幕限制）"
                    else -> "$it FPS"
                }
            }
            choices("弹幕刷新率", labels, rates.indexOf(fps)) {
                editOption { data.edit().putInt("fps", rates[it]).apply() }
                changed()
            }
        }
        switch("彩色弹幕", "colored", true)
        if (!demo) switch("弹幕自适应节能", "adaptiveOverlay", true)
        option("编辑屏蔽词") {
            val current = pending()
            library.run({ it.keywords() }) {
                if (current()) edit(dialogs, it, false, changed, onCancel)
            }
        }
        option("编辑正则表达式") { edit(dialogs, words("patterns"), true, changed, onCancel) }
        switch("双击返回退出直播间", "doubleBack")
        if (includeMigration) {
            option("从旧版手机配置导入弹幕偏好", action = phone::choose)
            option("撤销上次偏好导入") { phone.preview(null) }
        }
        return items
    }

    private fun edit(
        dialogs: TvDialogs, current: List<String>, regex: Boolean, changed: () -> Unit, parent: () -> Unit,
    ) {
        val field = EditText(host).apply {
            setText(current.joinToString("\n"))
            hint = "每行一条"
            minLines = 3
            maxLines = 7
        }
        dialogs.show(AlertDialog.Builder(host).setTitle(if (regex) "正则表达式" else "普通屏蔽词")
            .setView(field).setNegativeButton("取消") { dialog, _ -> dialog.cancel() }
            .setPositiveButton("保存") { _, _ ->
                val values = field.text.toString().lines().map { it.trim() }.filter { it.isNotEmpty() }.distinct()
                library.run({
                    if (regex) validPatterns(values)
                    else {
                        it.saveKeywords(org.json.JSONArray(values).toString().toByteArray())
                        true
                    }
                }) { ok ->
                    if (ok) {
                        if (regex) data.edit().putStringSet("patterns", values.toSet()).apply()
                        changed()
                    } else host.notice("正则表达式无效或超出限制，保留原设置")
                }
            })
        dialogs.restoreOnCancel(parent)
    }
}
