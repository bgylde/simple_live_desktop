package org.simplelive.mobile

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.ByteArrayOutputStream
import java.util.UUID
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.danmaku.DanmakuStyle

/** 仅测试临时偏好文件，使用设备实际的 JsonReader、JsonWriter 和 SharedPreferences。 */
@RunWith(AndroidJUnit4::class)
class ProfileDeviceTest {
    private val target = InstrumentationRegistry.getInstrumentation().targetContext
    private val prefix = "profile-test-${UUID.randomUUID()}-"
    private val files = mutableSetOf<String>()
    private val context = object : ContextWrapper(target) {
        override fun getSharedPreferences(name: String, mode: Int): SharedPreferences {
            files.add(prefix + name)
            return super.getSharedPreferences(prefix + name, mode)
        }
    }
    private fun prefs(file: String) = context.getSharedPreferences(file, Context.MODE_PRIVATE)

    @After fun clean() {
        for (file in files) target.deleteSharedPreferences(file)
    }

    private fun read(input: String): Profile {
        val bytes = input.toByteArray()
        return try {
            Profile.read(bytes)
        } finally {
            assertTrue("配置临时内容应清空", bytes.all { it == 0.toByte() })
        }
    }

    @Test fun flutterPreviewIsReadOnlyAndImportsOnlyChosenGroups() {
        val sample = """{"type":"simple_live","version":1,"platform":"ios","time":1234,
            "config":{"ThemeMode":2,"HomeSort":"user,follow,recommend,category","DanmuOpacity":0.85,
                "DanmuFontWeight":7,"UpdateFollowThreadCount":20,"RoomAutoExitDuration":42,
                "QualityLevelCellular":2,"DanmuArea":0.351,"SiteSort":"douyu,douyu,huya,douyin",
                "WebDAVUri":"ignored","DouyinCookie":"ignored"},
            "android":{"doubleTapPause":true,"autoListen":true,"fps":0},
            "shield":{"普通词":"普通词","/123/":"/123/"}}"""
        val profile = read("\uFEFF$sample")
        assertEquals(9, profile.count)
        assertEquals(6, profile.skipped)
        assertEquals(listOf("普通词"), profile.words)
        val watch = prefs("watch")
        assertTrue(watch.all.isEmpty())
        profile.applyTo(context, setOf(ProfilePart.DANMAKU, ProfilePart.FOLLOW))
        assertEquals(mapOf("opacity" to 85, "danmuFontWeight" to 7, "fps" to 0), watch.all)
        assertEquals(20, prefs("follow").getInt("updateFollowThreadCount", -1))
        assertTrue(prefs("appearance").all.isEmpty())
        profile.applyTo(context, profile.parts.keys)
        assertEquals(42, watch.getInt("roomTimerMinutes", -1))
        assertEquals("HIGH", watch.getString("mobileQuality", ""))
        assertTrue(watch.getBoolean("doubleTapPause", false))
        assertFalse(watch.contains("autoListen"))
        assertEquals(setOf("HomeSort", "ThemeMode"), prefs("appearance").all.keys)
    }

    @Test fun exportsNoConnectionSettingsOrRegexAndRoundTripsAfterReset() {
        val watch = prefs("watch")
        watch.edit().putString("patterns", "ignored").putString("ttwid", "ignored")
            .putString("BilibiliCookie", "ignored").putString("kWebDAVPassword", "ignored")
            .putBoolean("autoListen", true).putInt("size", 21).putInt("area", 70)
            .putString("mobileQuality", "LOW").putInt("speed", 150).apply()
        val out = ByteArrayOutputStream()
        context.writeProfile(out, listOf("合成词", "/ignored/"))
        val text = out.toString("UTF-8")
        assertFalse(text.contains("ignored"))
        assertFalse(text.contains("autoListen"))
        val json = JSONObject(text)
        assertEquals(0.7, json.getJSONObject("config").getDouble("DanmuArea"), 0.0001)
        assertEquals(1, json.getJSONObject("shield").length())
        val profile = read(text)
        assertEquals(0, profile.skipped)
        context.resetProfile()
        assertFalse(watch.contains("autoListen"))
        assertFalse(watch.contains("size"))
        assertTrue(watch.contains("patterns"))
        profile.applyTo(context, profile.parts.keys)
        assertEquals(21, watch.getInt("size", -1))
        assertEquals(70, watch.getInt("area", -1))
        assertEquals(150, watch.getInt("speed", -1))
        assertEquals("LOW", watch.getString("mobileQuality", ""))
    }

    @Test fun overlayFpsDefaultsToAutoAndPreservesRatesFromOtherDisplays() {
        val watch = prefs("watch")
        fun export(): String {
            val out = ByteArrayOutputStream()
            context.writeProfile(out, emptyList())
            return out.toString("UTF-8")
        }
        assertEquals(DanmakuStyle.FPS_AUTO, JSONObject(export()).getJSONObject("android").getInt("fps"))
        for (fps in listOf(DanmakuStyle.FPS_AUTO, 20, 30, 60, 75, 90, 120, 144, 165, 240, 280)) {
            watch.edit().putInt("fps", fps).apply()
            val text = export()
            assertEquals(fps, JSONObject(text).getJSONObject("android").getInt("fps"))
            watch.edit().remove("fps").apply()
            read(text).applyTo(context, setOf(ProfilePart.DANMAKU))
            assertEquals(fps, watch.getInt("fps", -1))
        }
        context.resetProfile()
        assertEquals(DanmakuStyle.FPS_AUTO, JSONObject(export()).getJSONObject("android").getInt("fps"))
    }

    @Test fun invalidOverlayFpsNeverOverridesExistingPreference() {
        val watch = prefs("watch")
        watch.edit().putInt("fps", 120).apply()
        for (invalid in listOf("-1", "1", "24", "59", "119.88", "4294967356", "\"120\"")) {
            val profile = read("""{"type":"simple_live","platform":"android","version":1,
                "config":{},"android":{"fps":$invalid},"shield":{}}""")
            assertEquals(1, profile.skipped)
            profile.applyTo(context, setOf(ProfilePart.DANMAKU))
            assertEquals(120, watch.getInt("fps", -1))
        }
    }

    @Test fun rejectsDuplicateKeysTrailingDataAndInvalidVersionsBeforeImport() {
        val sample = """{"type":"simple_live","platform":"android","version":1,"config":{},"shield":{}}"""
        for (bad in listOf(sample + "{}", sample.replace(":1", ":2"), sample.dropLast(1),
                sample.replaceFirst("{}", """{"ThemeMode":0,"ThemeMode":2}"""),
                sample.replaceFirst("{}", """{"DanmuArea":1e999}"""),
                sample.replace("\"shield\":{}", """"shield":{"a":"b"}"""))) {
            assertTrue(runCatching { read(bad) }.exceptionOrNull() is Exception)
        }
        assertTrue(files.isEmpty())
    }
}
