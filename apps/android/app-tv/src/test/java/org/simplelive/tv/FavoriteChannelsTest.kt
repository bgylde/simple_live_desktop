package org.simplelive.tv

import org.junit.Assert.*
import org.junit.Test
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.RoomPage

class FavoriteChannelsTest {
    // 故意保留已取消的回调，可在下一批完成后交付旧结果。
    private class Source : ChannelSource {
        val pages = ArrayDeque<Pair<Int, (DirectoryPage?) -> Unit>>()
        val batches = ArrayDeque<Pair<List<RoomInfo>, (ChannelStatus?) -> Unit>>()
        override fun read(number: Int, done: (DirectoryPage?) -> Unit) {
            pages.addLast(number to done)
        }
        override fun check(rows: List<RoomInfo>, done: (ChannelStatus?) -> Unit) {
            assertTrue(rows.size in 1..4)
            batches.addLast(rows to done)
        }
        override fun cancel() = Unit
    }

    private val source = Source()
    private var shown = emptyList<String>()
    private val scan = FavoriteChannels(source) { rows ->
        assertTrue(rows.all { it.live })
        shown = rows.map { it.key }
    }
    private fun room(id: Int) = RoomInfo("huya", "$id", "", "", "", "", 0, false)
    private fun page(number: Int, ids: IntRange, more: Boolean) =
        DirectoryPage(number, RoomPage(ids.map(::room), more))

    @Test fun scansFromCurrentPageButPublishesInLibraryOrderWithoutRepeatProbes() {
        val known = setOf("huya:48", "huya:49", "huya:99")
        val checked = mutableSetOf<String>()
        scan.refresh(2, known)
        for (number in listOf(2, 3, 1)) {
            val (requested, done) = source.pages.removeFirst()
            assertEquals(number, requested)
            val ids = ((number - 1) * 48 + 1)..minOf(101, number * 48)
            done(page(number, ids, number < 3))
            if (number == 2) assertEquals(listOf("huya:49"), shown)
            while (source.batches.isNotEmpty()) {
                assertEquals(1, source.batches.size)
                assertTrue(source.pages.isEmpty())
                val (rows, finish) = source.batches.removeFirst()
                finish(checkChannels(rows) {
                    assertTrue(it.key !in known && checked.add(it.key))
                    it.id.toInt() in listOf(1, 47, 50, 96, 97, 101)
                })
            }
        }
        assertEquals(98, checked.size)
        assertTrue(source.pages.isEmpty())
        assertEquals(listOf(1, 47, 48, 49, 50, 96, 97, 99, 101).map { room(it).key }, shown)
    }

    @Test fun pausedScanRetriesOnlyItsPendingBatchAndIgnoresLateCallbacks() {
        scan.refresh(1, emptySet())
        val oldRead = source.pages.removeFirst().second
        scan.refresh(1, emptySet())
        source.pages.removeFirst().second(page(1, 1..9, true))
        oldRead(page(1, 100..106, false))
        assertEquals(1, source.batches.size)
        source.batches.removeFirst().second(ChannelStatus(setOf("huya:2")))
        val (oldRows, oldStatus) = source.batches.removeFirst()
        scan.pause()
        scan.resume()
        scan.resume()
        val (retry, done) = source.batches.removeFirst()
        assertEquals((5..8).map(::room), retry)
        assertEquals(oldRows, retry)
        done(ChannelStatus(setOf("huya:7")))
        oldStatus(ChannelStatus(setOf("huya:6"), stop = true))
        assertEquals(listOf("huya:2", "huya:7"), shown)
        assertEquals(1, source.batches.size)
        source.batches.removeFirst().second(ChannelStatus(emptySet()))
        val (number, late) = source.pages.removeFirst()
        assertEquals(2, number)
        scan.cancel()
        late(page(2, 10..14, false))
        scan.resume()
        assertTrue(source.pages.isEmpty() && source.batches.isEmpty())
        assertEquals(listOf("huya:2", "huya:7"), shown)
    }

    @Test fun rateLimitStopsImmediatelyButRetainsEarlierConfirmedRooms() {
        scan.refresh(1, setOf("huya:2"), paused = true)
        assertTrue(source.pages.isEmpty())
        scan.resume()
        source.pages.removeFirst().second(page(1, 1..9, true))
        val (rows, done) = source.batches.removeFirst()
        done(checkChannels(rows) {
            when (it.id) {
                "1" -> throw LiveException.NotFound()
                "3" -> true
                "4" -> throw LiveException.RateLimited()
                else -> error("限流后仍在查询")
            }
        })
        assertEquals(listOf("huya:2", "huya:3"), shown)
        assertTrue(source.pages.isEmpty() && source.batches.isEmpty())
        assertTrue(checkChannels((1..4).map(::room)) { throw LiveException.Timeout() }.stop)
        assertThrows(LiveException.Cancelled::class.java) {
            checkChannels(rows) { throw LiveException.Cancelled() }
        }
    }

    @Test fun nextAutoSwitchChannelSkipsOfflineAndWrapsAround() {
        val r1 = RoomInfo("huya", "1", "A", "", "", "", 0, true)
        val r2 = RoomInfo("huya", "2", "B", "", "", "", 0, false)
        val r3 = RoomInfo("huya", "3", "C", "", "", "", 0, true)
        assertEquals("huya:3", nextAutoSwitchChannel(listOf(r1, r2, r3), "huya:1")?.key)
        assertEquals("huya:1", nextAutoSwitchChannel(listOf(r1, r2, r3), "huya:3")?.key)
        assertNull(nextAutoSwitchChannel(listOf(r1), "huya:1"))
        assertNull(nextAutoSwitchChannel(listOf(r2), "huya:2"))
    }

    @Test fun wakeSkipsUnavailableRoomOnLastPageAndRechecksEarlierFavorites() {
        scan.refresh(2, setOf("huya:49", "huya:1"))
        source.pages.removeFirst().second(page(2, 49..49, false))
        source.pages.removeFirst().second(page(1, 1..48, true))
        assertEquals(listOf("huya:1", "huya:49"), shown)
        val late = source.batches.removeFirst().second

        scan.refresh(2, emptySet(), skip = "huya:49")
        late(ChannelStatus(setOf("huya:2")))
        assertTrue(shown.isEmpty())
        source.pages.removeFirst().second(page(2, 49..49, false))
        assertTrue(source.batches.isEmpty())
        val (number, done) = source.pages.removeFirst()
        assertEquals(1, number)
        done(page(1, 1..48, true))
        val (rows, finish) = source.batches.removeFirst()
        assertEquals((1..4).map(::room), rows)
        finish(ChannelStatus(setOf("huya:3"), stop = true))
        assertEquals(listOf("huya:3"), shown)
        assertTrue(source.pages.isEmpty() && source.batches.isEmpty())
    }

    @Test fun clampedStartAndDuplicateRowsDoNotDisplaceKnownChannelsOnReadFailure() {
        scan.refresh(8, setOf("huya:49", "huya:50", "douyu:49"))
        source.pages.removeFirst().second(page(3, 49..50, false))
        val (first, done) = source.pages.removeFirst()
        assertEquals(1, first)
        val sameId = room(49).copy(site = "douyu")
        done(DirectoryPage(1, RoomPage(listOf(sameId, room(49)), true)))
        val (second, fail) = source.pages.removeFirst()
        assertEquals(2, second)
        fail(null)
        assertEquals(listOf("douyu:49", "huya:49", "huya:50"), shown)
        assertTrue(source.pages.isEmpty() && source.batches.isEmpty())
    }
}
