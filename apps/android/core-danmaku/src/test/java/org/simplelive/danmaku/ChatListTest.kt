package org.simplelive.danmaku

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.simple_live_ffi.ChatBatch
import uniffi.simple_live_ffi.ChatDetail
import uniffi.simple_live_ffi.ChatItem
import uniffi.simple_live_ffi.ChatUpdate

class ChatListTest {
    @Test fun normalBurstCannotEvictPaidMessagesAndOnlyNewestDuplicateSurvives() {
        fun paidLine(id: Int, key: String? = null, end: Long = 600) =
            ChatLine(id.toLong(), 0, "", "", 0, SuperChat(key, 30, 500, end, 0))
        val previous = listOf(paidLine(1, "duplicate"), paidLine(2), paidLine(3, end = 540))
        val burst = (4L..204L).map { ChatLine(it, 0, "", "", 0, null) }
        val result = previous.appendChat(burst + paidLine(205, "duplicate"), 540)
        assertEquals(listOf(2L) + (25L..205L), result.map { it.sequence })
        val next = result.appendChat((206..235).map { paidLine(it) }, 550)
        assertEquals(200, next.size)
        assertEquals((216L..235L).toList(), next.filter { it.superChat != null }.map { it.sequence })
        assertEquals(180, next.appendChat(emptyList(), 600).size)
    }

    @Test fun pinnedTranscriptReplacesThePlaceholderWithoutRestartingItsOverlay() {
        var sequence = 0L
        fun pinned(id: String?, text: String, placeholder: Boolean = false, end: Long? = null) =
            ChatDetail.Pinned(id, "访客", text, if (placeholder) null else "¥1.25", 500, end, -1, -2, placeholder)
        fun batch(time: Long, vararg rows: ChatDetail) =
            ChatUpdate(ChatBatch(emptyList(), 0), false, 1, rows.toList()).lines(time, 510) { ++sequence }
        val first = batch(100, pinned("007", "语音", true), pinned("7", "正文", end = 550))
        assertNull(first[0].superChat?.priceLabel)
        val result = first.appendChat(batch(125, pinned("007", "正文"), pinned(null, "正文"),
            pinned(null, "正文"), pinned("008", "已过期", end = 510)), 510)
        assertEquals(listOf(1L, 2L, 4L, 5L), result.map { it.sequence })
        assertEquals(100L, result[0].receivedAtMs)
        assertEquals("¥1.25", result[0].superChat?.priceLabel)
        assertEquals("正文", result[0].text)
        assertNull(result[0].superChat?.endTime)
        assertEquals(3, result.appendChat(emptyList(), 550).size)
    }

    private val paid = ChatDetail.SuperChat("42", "访客", "付费留言", 30, 500, 560, -7, -8)

    @Test fun sharesTextAndPreservesSequenceMetadataAndPrivacy() {
        val normal = ChatItem("普通消息", -9, "top")
        val update = ChatUpdate(
            ChatBatch(listOf(normal), 0),
            false, 1, listOf(ChatDetail.Message(0, "访客"), paid),
        )
        var next = 40L
        val lines = update.lines(120, 559) { ++next }
        assertEquals(listOf(41L, 42L), lines.map { it.sequence })
        assertTrue(lines.all { it.receivedAtMs == 120L && it.user == "访客" })
        assertTrue(normal.text === lines.first().text)
        assertNull(lines.first().superChat)
        assertEquals(-9, lines.first().color)
        assertEquals(-7, lines.last().color)
        val details = checkNotNull(lines.last().superChat)
        assertEquals("42", details.messageId)
        assertEquals(30, details.price)
        assertEquals(500L, details.startTime)
        assertEquals(560L, details.endTime)
        assertEquals(-8, details.bottomColor)
        assertFalse(lines.toString().contains("访客"))
        assertFalse(lines.toString().contains("留言"))
    }

    @Test fun expiryAndInvalidIndicesDoNotConsumeSequenceNumbers() {
        val update = ChatUpdate(
            ChatBatch(emptyList(), 0), false, 1,
            listOf(ChatDetail.Message(-1, "访客"), paid, ChatDetail.Message(0, "访客")),
        )
        assertEquals(1, update.lines(120, 559) { 7 }.size)
        assertTrue(update.lines(120, 560) { error("已过期") }.isEmpty())
    }
}
