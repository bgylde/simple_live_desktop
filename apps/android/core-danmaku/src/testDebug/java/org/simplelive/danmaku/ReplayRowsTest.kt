package org.simplelive.danmaku

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.simple_live_ffi.ChatDetail
import uniffi.simple_live_ffi.ChatItem
import uniffi.simple_live_ffi.ChatListConfig

class ReplayRowsTest {
    private val rows = checkNotNull(replayRows)
    private val config = ChatListConfig(12, true, true, emptyList(), emptyList())
    private val items = List(63) { ChatItem("合成消息 $it", -1, "scroll") }

    @Test fun fixedSequenceKeepsThePaidSlotAndExpiresWithoutChangingTheOverlay() {
        val update = checkNotNull(rows.batch(config, items, 42, 0, 900))
        assertTrue(update.batch.items === items)
        assertEquals(12L, update.revision)
        assertEquals(64, update.rows.size)
        val lines = update.lines(1234, 909) { 1 }
        assertEquals(items.first().text, lines.first().text)
        val paid = checkNotNull(lines[1].superChat)
        assertEquals(30, paid.price)
        assertEquals(900L, paid.startTime)
        assertEquals(910L, paid.endTime)
        assertTrue(items.none { it.text == lines[1].text })
        assertEquals(63, update.lines(1234, 910) { 1 }.size)
    }

    @Test fun splittingBatchesOrDisablingOrdinaryChatKeepsTheSamePaidIds() {
        val onlyPaid = config.copy(messages = false)
        assertNull(rows.batch(onlyPaid, items.take(2), 42, 73, 900))
        val split = checkNotNull(rows.batch(onlyPaid, items.take(1), 42, 75, 900))
        val joined = checkNotNull(rows.batch(onlyPaid, items.take(3), 42, 73, 900))
        assertEquals(joined.rows, split.rows)
        assertEquals("demo-42-75", (split.rows.single() as ChatDetail.SuperChat).messageId)
        val onlyNormal = checkNotNull(rows.batch(config.copy(superChats = false), items, 42, 75, 900))
        assertTrue(onlyNormal.rows.all { it is ChatDetail.Message })
    }
}
