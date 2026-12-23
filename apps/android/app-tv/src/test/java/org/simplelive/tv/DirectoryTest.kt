package org.simplelive.tv

import org.junit.Assert.*
import org.junit.Test
import uniffi.simple_live_ffi.CategoryInfo
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.RoomPage

class DirectoryTest {
    private fun room(site: String, id: String) = RoomInfo(site, id, "", "", "", "", 0, false)

    @Test fun continuationKeepsCrossSiteIdsAndMergesLateStatusByKey() {
        val first = room("huya", "1")
        val second = room("douyu", "1")
        val third = room("douyu", "2")
        val feed = DirectoryFeed()
        assertEquals(listOf(first, second), feed.append(DirectoryPage(1, RoomPage(listOf(first, first, second), true))))
        assertEquals(listOf(third), feed.append(DirectoryPage(2, RoomPage(listOf(second, third), true))))
        feed.updateStatus(listOf(first.copy(live = true), second))
        assertEquals(listOf(first.copy(live = true), second, third), feed.rows)
        assertEquals(1, feed.batch(second.key))
        assertEquals(2, feed.batch(third.key))
        assertEquals(second.key, feed.firstInBatch(1, "douyu"))
        assertNull(feed.firstInBatch(2, "huya"))
        assertTrue(feed.hasMore)
        assertTrue(feed.append(DirectoryPage(3, RoomPage(listOf(second, third), true))).isEmpty())
        assertFalse(feed.hasMore)
        assertEquals(2, feed.number)
    }

    @Test fun emptyOrClampedContinuationStopsWithoutDiscardingEarlierRows() {
        for (end in listOf(DirectoryPage(2, RoomPage(emptyList(), true)),
            DirectoryPage(1, RoomPage(listOf(room("douyu", "8")), false)))) {
            val feed = DirectoryFeed()
            val first = room("bilibili", "7")
            feed.append(DirectoryPage(1, RoomPage(listOf(first), true)))
            assertTrue(feed.append(end).isEmpty())
            assertEquals(listOf(first), feed.rows)
            assertFalse(feed.hasMore)
        }
    }

    @Test fun deletedLastPageUsesThePageActuallyReturnedByStorage() {
        fun verify(requested: Int, last: Int) {
            var reads = 0
            val result = storedPage(requested) { page ->
                reads++
                val actual = minOf(page, last)
                val room = RoomInfo("huya", actual.toString(), "", "", "", "", 0, false)
                RoomPage(listOf(room), actual < last)
            }
            val expected = minOf(requested, last)
            assertEquals(expected, result.number)
            assertEquals(expected.toString(), result.data.rooms.single().id)
            assertEquals(expected < last, result.data.hasMore)
            assertTrue(reads <= if (requested < last) 1 else 14)
        }
        verify(2, 1)
        verify(3, 2)
        verify(3, 3)
        verify(2, 4)
        verify(2048, 25)
        assertEquals(1, storedPage(8) { RoomPage(emptyList(), false) }.number)
    }

    @Test fun categoryParentsWithMatchingChildIdsRemainDistinct() {
        val a = CategoryInfo("1", "A", "足球", "运动", "")
        val b = CategoryInfo("1", "B", "放映厅", "娱乐", "")
        val c = CategoryInfo("2", "A", "篮球", "运动", "")
        val groups = categoryGroups(listOf(a, b, c, a))
        assertEquals(listOf("运动", "娱乐"), groups.map { it.name })
        assertEquals(listOf(a, c), groups.first().items)
        assertEquals(listOf(b), groups.last().items)
        assertTrue(categoryGroups(emptyList()).isEmpty())
    }

    @Test fun emptyQueryAndLinkCannotReplaceTheActiveRoomNumber() {
        assertNull(directoryInput("　 ", direct = false))
        assertNull(directoryInput("　 ", direct = true))
        assertNull(directoryInput("https://example.invalid/1", direct = true))
        assertNull(directoryInput("a b", direct = true))
        assertEquals("ab_12", directoryInput("  ab_12 ", direct = true))
        assertEquals("游戏 直播", directoryInput(" 游戏 直播 ", direct = false))
    }
}
