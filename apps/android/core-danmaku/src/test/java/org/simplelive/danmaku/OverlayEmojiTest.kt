package org.simplelive.danmaku

import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test

class OverlayEmojiTest {
    @Test fun plainAndSupportedTextKeepTheOriginalString() {
        val plain = "中文 Cafe\u0301 123 𠀀"
        assertSame(plain, overlayEmoji(plain) { error("普通文本不应逐字查字形") })
        val withEmoji = "晚霞 🌅 和 👩🏽‍💻"
        val checks = mutableListOf<String>()
        assertSame(withEmoji, overlayEmoji(withEmoji) { checks.add(it) })
        assertEquals(listOf("🌅", "👩🏽‍💻"), checks)
    }

    @Test fun onlyMissingEmojiChangeAndSurroundingTextSurvives() {
        val text = "晚霞 🌅，海边 🌊，掌声 👏"
        assertEquals("晚霞 [日出]，海边 🌊，掌声 [表情]", overlayEmoji(text) { it == "🌊" })
    }

    @Test fun missingJoinedEmojiFlagsModifiersAndSelectorsBecomeOneLabelEach() {
        val flag = "🏴\uDB40\uDC67\uDB40\uDC62\uDB40\uDC65\uDB40\uDC6E\uDB40\uDC67\uDB40\uDC7F"
        val symbols = listOf("☀️", "👍🏿", "👩🏽‍💻", "🏳️‍🌈", "🇨🇳", "1️⃣", flag)
        val checks = mutableListOf<String>()
        val displayed = overlayEmoji(symbols.joinToString("") + "尾") {
            checks.add(it)
            false
        }
        assertEquals(symbols, checks)
        assertEquals("[太阳][赞]" + "[表情]".repeat(5) + "尾", displayed)
    }
}
