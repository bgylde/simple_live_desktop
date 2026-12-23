package org.simplelive.tv

import org.simplelive.android.coverUrl

import org.junit.Assert.*
import org.junit.Test
import uniffi.simple_live_ffi.RoomInfo

class NavigationTest {
    @Test fun restoresByCanonicalKeyOrNearestNeighbour() {
        val keys = listOf("huya:8", "douyu:8")
        assertEquals(0, restoreIndex(keys, "huya:8", 1))
        assertEquals(1, restoreIndex(keys, "huya:9", 12))
        assertEquals(-1, restoreIndex(emptyList(), "huya:8", 2))
    }

    @Test fun removedCardPrefersSurvivingVisibleNeighborsBeforeOldPosition() {
        val keys = (1..32).map { "huya:$it" }
        val neighbors = neighborKeys(keys, 12, 12..19)
        assertEquals("huya:14", neighbors.first())
        assertFalse("huya:13" in neighbors)
        val reduced = keys.drop(4) - "huya:13"
        assertEquals(8, restoreIndex(reduced, "huya:13", 12, neighbors))
        // 12 在视口外，原视口里的 15 优先。原卡片仍存在时始终先按原键定位。
        val moreMissing = reduced - "huya:14"
        assertEquals("huya:15", moreMissing[restoreIndex(moreMissing, "huya:13", 12, neighbors)])
        assertEquals(0, restoreIndex(listOf("huya:13") + reduced, "huya:13", 12, neighbors))
        assertEquals(1, restoreIndex(listOf("douyu:13", "douyu:14"), "huya:13", 12, neighbors))
        assertTrue(neighborKeys(keys, -1).isEmpty())
    }

    @Test fun longOkDoesNotOpenControls() {
        val press = ConfirmPress()
        press.begin(23)
        assertTrue(press.consume()) // 计时任务先到
        assertFalse(press.consume(23))
        assertFalse(press.consume(23))
        press.begin(23)
        assertTrue(press.consume(23)) // 系统长按事件先到
        assertFalse(press.consume())
        assertFalse(press.consume(23))
    }

    @Test fun onlyTheMatchingActiveConfirmKeyCanFinish() {
        val press = ConfirmPress()
        assertFalse(press.consume())
        press.begin(23)
        assertFalse(press.consume(66))
        assertTrue(press.consume(23))
        press.begin(66)
        press.cancel()
        assertFalse(press.consume())
        assertFalse(press.consume(66))
        press.begin(66)
        assertTrue(press.consume(66))
    }

    @Test fun rapidChannelsWrapFromPendingSelection() {
        val first = RoomInfo("huya", "1", "", "", "", "", 0, true)
        val second = first.copy(site = "douyu")
        val last = first.copy(id = "2")
        val rows = mutableListOf(first, second, last)
        val selection = ChannelSelection(rows, second.copy(title = "已更新"))
        assertSame(first, ChannelSelection(rows, null).move(1))
        assertSame(last, ChannelSelection(rows, first.copy(id = "3")).move(-1))
        assertNull(ChannelSelection(emptyList(), first).move(1))
        rows.clear()
        assertSame(last, selection.move(1))
        assertSame(first, selection.move(1))
        assertSame(last, selection.move(-1))
        assertSame(second, selection.move(-1))
    }

    @Test fun localAndUnrelatedCoverUrisAreRejected() {
        assertNull(coverUrl("file:///data/private"))
        assertNull(coverUrl("https://huya.com@127.0.0.1/x"))
        assertNull(coverUrl("https://x.huya.com.invalid/x"))
        assertEquals("https://i0.hdslb.com/a", coverUrl("//i0.hdslb.com/a"))
    }

    @Test fun syncTabIsBetweenHistoryAndSearchWhileHomePrecedesCategory() {
        val tabs = Tab.entries
        assertEquals(Tab.CATEGORY, tabs[tabs.indexOf(Tab.HOME) + 1])
        assertTrue(tabs.indexOf(Tab.HISTORY) < tabs.indexOf(Tab.SYNC))
        assertTrue(tabs.indexOf(Tab.SYNC) < tabs.indexOf(Tab.SEARCH))
        assertEquals("同步", Tab.SYNC.label)
    }
}
