package org.simplelive.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class FollowNotifyEngineTest {
    private fun item(id: String, live: Boolean) = FollowNotifyEngine.StatusItem(
        key = "bilibili/$id",
        site = "bilibili",
        roomId = id,
        name = "主播$id",
        title = "标题$id",
        live = live,
    )

    @Test
    fun initialBaselineDoesNotNotifyAlreadyLiveRooms() {
        val notify = FollowNotifyEngine.computeTransitions(
            previous = emptyMap(),
            initialized = false,
            current = listOf(item("1", true), item("2", false)),
        )
        assertTrue(notify.isEmpty())
    }

    @Test
    fun notifiesOnlyOnOfflineToLiveTransitions() {
        val prev = mapOf("bilibili/1" to true, "bilibili/2" to false, "bilibili/3" to false)
        val notify = FollowNotifyEngine.computeTransitions(
            previous = prev,
            initialized = true,
            current = listOf(item("1", true), item("2", true), item("3", false), item("4", true)),
        )
        assertEquals(listOf("2"), notify.map { it.roomId })

        val next = FollowNotifyEngine.computeTransitions(
            previous = mapOf("bilibili/2" to false),
            initialized = true,
            current = listOf(item("2", true)),
        )
        assertEquals(listOf("2"), next.map { it.roomId })
    }
}
