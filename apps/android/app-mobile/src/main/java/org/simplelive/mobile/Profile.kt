package org.simplelive.mobile

import android.content.Context
import android.util.JsonReader
import android.util.JsonToken
import android.util.JsonWriter
import java.io.ByteArrayInputStream
import java.io.InputStreamReader
import java.io.OutputStream
import java.math.BigDecimal
import org.simplelive.danmaku.DanmakuStyle
import org.simplelive.player.Backend
import org.simplelive.player.BufferProfile

/** 只互换明确列出的偏好。旧版设置还可能有登录状态和 WebDAV 连接信息。 */
private class Field(
    val name: String,
    val key: String,
    val default: Any,
    val file: String = "watch",
    val section: String = "config",
    val encode: (Any) -> Any = { it },
    val decode: (Any) -> Any?,
)

private fun flag(name: String, key: String, default: Boolean, file: String = "watch", section: String = "config") =
    Field(name, key, default, file, section) { it as? Boolean }

private fun number(name: String, key: String, default: Int, values: Iterable<Int>,
                   file: String = "watch", section: String = "config", units: Int = 0) =
    Field(name, key, default, file, section, encode = { if (units == 0) it else (it as Int).toDouble() / units }) { raw ->
        val value = raw as? BigDecimal
        if (value == null) null else {
            val scaled = if (units == 0) value else value.multiply(units.toBigDecimal())
            values.firstOrNull { scaled.compareTo(it.toBigDecimal()) == 0 }
        }
    }

private fun order(name: String, choices: Collection<String>) =
    Field(name, name, choices.joinToString(","), "appearance") { raw ->
        val ids = (raw as? String)?.split(',')
        if (ids != null && ids.size == choices.size && ids.toSet() == choices.toSet()) raw else null
    }

private fun indexed(name: String, key: String, default: Enum<*>, values: List<Enum<*>>) =
    Field(name, key, default.name, encode = { stored -> values.indexOfFirst { it.name == stored } }) { raw ->
        values.firstOrNull { raw is BigDecimal && raw.compareTo(it.ordinal.toBigDecimal()) == 0 }?.name
    }

// 与电视端一致，保留其他屏幕提供的高刷档位。画布会按当前屏幕限制实际刷新率。
private fun validOverlayFps(fps: Int) = fps == DanmakuStyle.FPS_AUTO || fps == 20 || fps == 30 || fps >= 60

private val fields = listOf(
    number("ThemeMode", "ThemeMode", 0, 0..2, "appearance"),
    Field("kStyleColor", "kStyleColor", 0xff3498dbL, "appearance") { raw ->
        swatches.keys.firstOrNull { raw is BigDecimal && raw.compareTo(it.toBigDecimal()) == 0 }
    },
    flag("kIsDynamic", "kIsDynamic", false, "appearance"),
    order("SiteSort", defaultSites), order("HomeSort", pageLabels.keys),
    flag("AutoUpdateFollowEnable", "autoUpdateFollowEnable", true, "follow"),
    number("AutoUpdateFollowDuration", "autoUpdateFollowDuration", 10, 1..1439, "follow"),
    number("UpdateFollowThreadCount", "updateFollowThreadCount", 0, 0..20, "follow"),
    flag("DanmuBlockRoomEmoji", "blockEmotes", false),
    flag("DanmuEnable", "danmaku", true),
    number("DanmuSize", "size", 16, 10..40, units = 1),
    number("DanmuFontWeight", "danmuFontWeight", 4, 1..9),
    number("DanmuArea", "area", 50, 10..100, units = 100),
    number("DanmuOpacity", "opacity", 85, 10..100, units = 100),
    number("DanmuTopMargin", "danmuTop", 0, 0..48, units = 1),
    number("DanmuBottomMargin", "danmuBottom", 0, 0..48, units = 1),
    number("ChatTextSize", "chatSize", 14, 8..36, units = 1),
    number("ChatTextGap", "chatGap", 4, 0..12, units = 1),
    flag("ChatBubbleStyle", "chatBubbles", false),
    flag("PlayerShowSuperChat", "showPlayerSc", true),
    flag("AutoExitEnable", "autoTimer", false),
    number("AutoExitDuration", "timerMinutes", 60, 1..1439),
    number("RoomAutoExitDuration", "roomTimerMinutes", 60, 1..1439),
    flag("AutoFullScreen", "autoFullscreen", false),
    flag("PIPHideDanmu", "hidePipDanmaku", true),
    indexed("ScaleMode", "scale", VideoScale.FIT, VideoScale.entries),
    indexed("QualityLevel", "quality", StartingQuality.MEDIUM, StartingQuality.entries),
    indexed("QualityLevelCellular", "mobileQuality", StartingQuality.MEDIUM, StartingQuality.entries),
    // 独立字段保留新播放器可选档位，旧端只读取 config 和 shield。
    Field("backend", "backend", Backend.MEDIA3.name, section = "android") { raw ->
        Backend.entries.firstOrNull { it.name == raw }?.name
    },
    Field("buffer", "buffer", BufferProfile.BALANCED.name, section = "android") { raw ->
        BufferProfile.entries.firstOrNull { it.name == raw }?.name
    },
    flag("allowHevcSoftware", "allowHevcSoftware", false, section = "android"),
    flag("doubleTapPause", "doubleTapPause", false, section = "android"),
    flag("adaptiveDanmaku", "adaptiveDanmaku", true, section = "android"),
    flag("messages", "messages", true, section = "android"),
    flag("superChats", "superChats", true, section = "android"),
    flag("color", "color", true, section = "android"),
    Field("fps", "fps", DanmakuStyle.FPS_AUTO, section = "android",
        encode = { (it as? Int)?.takeIf(::validOverlayFps) ?: DanmakuStyle.FPS_AUTO }) { raw ->
        try {
            (raw as? BigDecimal)?.intValueExact()?.takeIf(::validOverlayFps)
        } catch (_: ArithmeticException) {
            null
        }
    },
    number("speed", "speed", 100, listOf(50, 75, 100, 125, 150, 200), section = "android"),
)

private fun Context.preferences(file: String) = getSharedPreferences(file, Context.MODE_PRIVATE)

internal fun Context.writeProfile(out: OutputStream, words: List<String>) {
    val settings = fields.map { it.file }.distinct().associateWith { preferences(it).all }
    JsonWriter(out.writer(Charsets.UTF_8)).use { json ->
        json.beginObject()
            .name("type").value("simple_live")
            .name("version").value(1L)
            .name("platform").value("android")
            .name("time").value(System.currentTimeMillis())
        for ((section, options) in fields.groupBy { it.section }) {
            json.name(section).beginObject()
            for (field in options) {
                val value = settings.getValue(field.file)[field.key] ?: field.default
                json.name(field.name)
                when (val encoded = field.encode(value)) {
                    is String -> json.value(encoded)
                    is Number -> json.value(encoded)
                    is Boolean -> json.value(encoded)
                    else -> error("未知配置类型")
                }
            }
            json.endObject()
        }
        json.name("shield").beginObject()
        for (word in words) if (!word.looksLikePattern()) json.name(word).value(word)
        json.endObject().endObject()
    }
}

internal fun Context.resetProfile() {
    for ((file, options) in fields.groupBy { it.file }) {
        val editor = preferences(file).edit()
        for (option in options) editor.remove(option.key)
        if (file == "watch") {
            editor.remove("autoListen")
                .remove("defaultWatchMode")
                .remove("autoPipOnExit")
                .remove("autoSwitchOnOffline")
                .remove("autoSwitchInterval")
        }
        if (file == "follow") {
            editor.remove("liveNotifyEnabled")
                .remove("liveNotifyIntervalMinutes")
                .remove("followPreviewMode")
        }
        editor.apply()
    }
    FollowNotifyScheduler.sync(this, false, 15)
}

private fun String.looksLikePattern() = length >= 2 && startsWith('/') && endsWith('/')

internal enum class ProfilePart(val title: String) {
    APPEARANCE("外观和主页"), FOLLOW("关注设置"), DANMAKU("弹幕设置"), PLAYBACK("直播与聊天"), TIMER("定时关闭"),
}

private val Field.part: ProfilePart get() = when (file) {
    "appearance" -> ProfilePart.APPEARANCE
    "follow" -> ProfilePart.FOLLOW
    else -> when (key) {
        "autoTimer", "timerMinutes", "roomTimerMinutes" -> ProfilePart.TIMER
        "speed", "color", "fps", "superChats", "messages", "adaptiveDanmaku" -> ProfilePart.DANMAKU
        else -> if (name.startsWith("Danmu")) ProfilePart.DANMAKU else ProfilePart.PLAYBACK
    }
}

internal class Profile {
    private val values = mutableMapOf<Field, Any>()
    private val keywords = mutableListOf<String>()
    val words: List<String> get() = keywords
    val count get() = values.size
    val parts get() = values.keys.groupingBy { it.part }.eachCount()
    var skipped = 0
        private set
    var platform = ""
        private set

    fun applyTo(app: Context, selected: Set<ProfilePart>) {
        for ((file, options) in values.keys.filter { it.part in selected }.groupBy { it.file }) {
            val editor = app.preferences(file).edit()
            for (field in options) {
                when (val value = values.getValue(field)) {
                    is Int -> editor.putInt(field.key, value)
                    is Long -> editor.putLong(field.key, value)
                    is Boolean -> editor.putBoolean(field.key, value)
                    is String -> editor.putString(field.key, value)
                }
            }
            editor.apply()
        }
    }

    private fun JsonReader.obj(max: Int, consume: (String) -> Unit): Set<String> {
        val seen = mutableSetOf<String>()
        beginObject()
        while (hasNext()) {
            val key = nextName()
            require(seen.size < max && seen.add(key))
            consume(key)
        }
        endObject()
        return seen
    }

    private fun JsonReader.option(section: String, key: String) {
        val field = fields.firstOrNull { it.name == key && it.section == section }
        if (field == null) {
            skipValue()
            skipped++
            return
        }
        val raw: Any = when (peek()) {
            JsonToken.STRING -> nextString()
            JsonToken.BOOLEAN -> nextBoolean()
            JsonToken.NUMBER -> nextString().also { require(it.length <= 48) }.toBigDecimal().also {
                require(it.scale() in -32..32)
            }
            else -> error("配置项类型错误")
        }
        val mapped = field.decode(raw)
        if (mapped == null) skipped++ else values[field] = mapped
    }

    private fun parse(reader: JsonReader) = with(reader) {
        isLenient = false
        val names = obj(64) { section ->
            when (section) {
                "type" -> require(peek() == JsonToken.STRING && nextString() == "simple_live")
                "version" -> require(peek() == JsonToken.NUMBER && nextString() == "1")
                "platform" -> {
                    require(peek() == JsonToken.STRING)
                    platform = nextString()
                    require(platform in setOf("android", "ios", "windows", "macos", "linux", "fuchsia"))
                }
                "time" -> require(peek() == JsonToken.NUMBER && nextString().toLong() >= 0)
                "config", "android" -> obj(512) { option(section, it) }
                "shield" -> obj(512) { key ->
                    require(peek() == JsonToken.STRING && nextString() == key)
                    // Flutter 把用斜杠包裹的表达式和普通词保存在同一张表。绝不自动启用来自文件的正则。
                    if (key.isBlank() || key.length > 64 || key.any(Char::isISOControl) || key.looksLikePattern()) skipped++
                    else keywords.add(key)
                }
                else -> skipValue()
            }
        }
        require(names.containsAll(listOf("type", "version", "platform", "config", "shield")))
        require(peek() == JsonToken.END_DOCUMENT && keywords.size <= 256)
    }

    companion object {
        const val LIMIT = 256 * 1024

        fun read(bytes: ByteArray): Profile {
            try {
                require(bytes.size in 2..LIMIT)
                val offset = if (bytes.size >= 3 && bytes[0] == 0xef.toByte() &&
                    bytes[1] == 0xbb.toByte() && bytes[2] == 0xbf.toByte()) 3 else 0
                val stream = ByteArrayInputStream(bytes, offset, bytes.size - offset)
                return Profile().also { profile ->
                    JsonReader(InputStreamReader(stream, Charsets.UTF_8.newDecoder())).use { profile.parse(it) }
                }
            } finally {
                bytes.fill(0)
            }
        }
    }
}
