package org.simplelive.bridge

import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.ImportSummary
import uniffi.simple_live_ffi.LanPeer
import uniffi.simple_live_ffi.LanReceiver
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.SiteRequest

/** 仅用于宿主已隔离并建立回环转发的两个 AVD。没有 lanPair 参数时不打开网络或数据库。 */
@RunWith(AndroidJUnit4::class)
class LanPairDeviceTest {
    private val fixtures = linkedMapOf(
        Kind.TAGS to """[{"id":"pair-1","tag":"合成分组","userId":["huya_519001"]},{"id":"pair-2","tag":"空组","userId":[]}]""",
        Kind.FAVORITES to """[{"siteId":"huya","id":"huya_519001","roomId":"519001","userName":"合成关注🌙","face":"","tag":"合成分组","addTime":"2025-02-03T04:05:06.789Z"}]""",
        Kind.HISTORY to """[{"siteId":"bilibili","id":"bilibili_519003","roomId":"519003","userName":"合成历史","face":"","updateTime":"2025-02-03T04:47:06.789Z"}]""",
        Kind.KEYWORDS to """["合成词","🍀"]"""
    )

    // 分组先到，避免把相邻的关注和分组自动合为一次联合预览。
    private val steps = listOf(Kind.HISTORY, Kind.TAGS, Kind.FAVORITES, Kind.HISTORY, Kind.KEYWORDS, Kind.KEYWORDS)

    @Test fun transfer() {
        val role = InstrumentationRegistry.getArguments().getString("lanPair")
        assumeTrue("请显式指定 lanPair 角色", role != null)
        check(Build.HARDWARE == "ranchu" || Build.HARDWARE == "goldfish") { "仅限受控 Android 模拟器" }
        when (role) {
            "receiver" -> {
                // 独立参照库生成四份预期字节，接收库始终从空白开始。
                val expected = temporary { db ->
                    seed(db)
                    fixtures.keys.associateWith { db.exportList(it) }
                }
                temporary { db -> receive(db, expected) }
            }
            "sender" -> temporary { db -> send(db) }
            else -> error("lanPair 只接受 receiver 或 sender")
        }
    }

    private fun <T> temporary(block: (LiveLibrary) -> T): T {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val file = File.createTempFile("lan-pair-", ".db", context.cacheDir)
        check(file.delete())
        try {
            return LiveLibrary(file.path).use(block)
        } finally {
            for (suffix in listOf("-journal", "-wal", "-shm", "")) {
                val item = File(file.path + suffix)
                check(!item.exists() || item.delete()) { "临时数据库清理失败" }
            }
        }
    }

    private fun seed(db: LiveLibrary) {
        fixtures.forEach { (kind, json) ->
            val preview = db.preview(kind, json.toByteArray())
            preview.plan.use {
                assertTrue(preview.added > 0)
                assertEquals(preview.added, db.merge(it))
            }
        }
        assertTrue(db.followed("huya", "519001"))
        assertTrue(db.rooms(true, 1).rooms.single().id == "519003")
        assertTrue(db.keywords() == listOf("合成词", "🍀"))
    }

    private fun connect(request: SiteRequest): LanPeer {
        val deadline = SystemClock.elapsedRealtime() + 30_000L
        for (attempt in 1..10) {
            try {
                return request.peer("10.0.2.2")
            } catch (error: LiveException) {
                if (error !is LiveException.Network && error !is LiveException.Timeout) throw error
                if (attempt == 10 || SystemClock.elapsedRealtime() >= deadline) throw error
                Thread.sleep(1_000)
            }
        }
        error("未连接到转发端口")
    }

    private fun send(db: LiveLibrary) {
        seed(db)
        SiteRequest().use { request ->
            connect(request).use { discovered ->
                request.verifyPeer(discovered).use { peer ->
                    assertTrue("接收端类型不符", peer.label() == "10.0.2.2　Simple Live · android")
                    SiteRequest().use { cancelled ->
                        cancelled.cancel()
                        val failure = runCatching { cancelled.sendList(peer, db, Kind.KEYWORDS) }.exceptionOrNull()
                        assertTrue(failure is LiveException.Cancelled)
                    }
                    steps.forEachIndexed { index, kind ->
                        // 传输层只能暂存四份。留出收件箱轮询时间，已发送的 POST 不重试。
                        if (index == 3) Thread.sleep(2_000)
                        request.sendList(peer, db, kind)
                    }
                }
            }
        }
    }

    private fun next(session: LanReceiver, db: LiveLibrary, deadline: Long): ImportSummary {
        while (SystemClock.elapsedRealtime() < deadline) {
            val status = session.status()
            assertTrue(status.receiving && status.pending in 0..4)
            if (status.pending > 0) return checkNotNull(session.receive(db))
            Thread.sleep(50)
        }
        error("等待合成列表超时")
    }

    private fun receive(db: LiveLibrary, expected: Map<Kind, ByteArray>) {
        val accepted = mutableSetOf<Kind>()
        fun verify() {
            for ((kind, bytes) in expected) {
                val wanted = if (kind in accepted) bytes else "[]".toByteArray()
                assertTrue("接收库与已确认列表不一致", wanted.contentEquals(db.exportList(kind)))
            }
        }
        verify()
        LanReceiver().use { session ->
            try {
                assertTrue("无法开启 TCP 接收", session.status().receiving)
                val deadline = SystemClock.elapsedRealtime() + 90_000L
                InstrumentationRegistry.getInstrumentation().sendStatus(
                    0, Bundle().apply { putString("stream", "\nSLLAN READY\n") }
                )
                steps.forEachIndexed { index, kind ->
                    val preview = next(session, db, deadline)
                    preview.plan.use { plan ->
                        assertTrue("预期转发自模拟器回环", preview.sourceIp == "127.0.0.1")
                        assertEquals(kind, preview.collection)
                        assertFalse(preview.requestedOverlay)
                        assertTrue(preview.canMerge)
                        assertEquals(0, preview.conflicts)
                        verify() // 接收与预览均不应写库
                        if (kind in accepted) {
                            assertEquals(0, preview.added)
                            assertEquals(2, preview.skipped)
                        } else {
                            val count = if (kind == Kind.TAGS || kind == Kind.KEYWORDS) 2 else 1
                            assertEquals(count, preview.added)
                            assertEquals(0, preview.skipped)
                            if (index != 0) {
                                assertEquals(count, db.merge(plan))
                                assertTrue(runCatching { db.merge(plan) }.exceptionOrNull() is LiveException.Expired)
                                accepted += kind
                            }
                        }
                    }
                    verify() // 第一份取消，最后一份重复，其余显式确认
                }
                assertEquals(fixtures.keys, accepted)
                assertEquals(0, session.status().pending)
                assertNull(session.receive(db))
            } finally {
                session.stop()
            }
            session.stop()
            assertTrue(runCatching { session.status() }.exceptionOrNull() is LiveException.Cancelled)
            assertTrue(runCatching { session.receive(db) }.exceptionOrNull() is LiveException.Cancelled)
        }
        assertEquals(2, db.undo())
        accepted.remove(Kind.KEYWORDS)
        verify()
        assertEquals(0, db.undo())
    }
}
