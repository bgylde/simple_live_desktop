package org.simplelive.mobile

import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.FutureTask
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit.SECONDS
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.LiveLibrary

/** 不建立网络连接。用内存中的 SignalR 帧测试真实回调、串行数据库队列和 Rust 导入预览。 */
@RunWith(AndroidJUnit4::class)
class RemoteSyncDeviceTest {
    private class Channel(private val request: Request, val listener: WebSocketListener) : WebSocket {
        val sent = mutableListOf<JSONObject>()
        var cancelled = false
        override fun request() = request
        override fun queueSize() = 0L
        override fun send(text: String): Boolean {
            check(!cancelled && text.endsWith('\u001e'))
            sent.add(JSONObject(text.dropLast(1)))
            return true
        }
        override fun send(bytes: ByteString): Boolean = error("房间只允许 JSON 文本")
        override fun close(code: Int, reason: String?) = true
        override fun cancel() { cancelled = true }
        fun receive(vararg frames: String) {
            listener.onMessage(this, frames.joinToString("\u001e", postfix = "\u001e"))
        }
    }

    private val inst = InstrumentationRegistry.getInstrumentation()
    private val library = Library(":memory:") { error("临时库操作失败") }
    private lateinit var channel: Channel
    private val sync = RemoteSync(library, {}, object : WebSocket.Factory {
        override fun newWebSocket(request: Request, listener: WebSocketListener): WebSocket =
            Channel(request, listener).also { channel = it }
    })
    private val users = """{"type":1,"target":"onUserUpdated","arguments":[[
        {"platform":"android","app":"Simple Live","shortId":"first","version":"1","isCreator":true},
        {"platform":"tv","app":"Simple Live","shortId":"other","version":"1","isCreator":false}]]}"""
    private val received = """{"type":1,"target":"onShieldWordReceived","arguments":[true,"[\"收到\"]"]}"""

    private fun <T> ui(block: () -> T): T {
        val task = FutureTask { block() }
        inst.runOnMainSync(task)
        return task.get()
    }

    private fun <T> storage(block: (LiveLibrary) -> T): T {
        val result = LinkedBlockingQueue<Result<T>>()
        library.run(block, { result.add(Result.failure(it)) }) { result.add(Result.success(it)) }
        return checkNotNull(result.poll(5, SECONDS)).getOrThrow()
    }

    private fun await(condition: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + 5000
        while (SystemClock.elapsedRealtime() < end) {
            if (ui(condition)) return
            SystemClock.sleep(20)
        }
        fail("等待同步状态变化超时")
    }

    @After fun close() {
        ui { sync.stop() }
        library.close()
    }

    private fun enter(join: Boolean = false) {
        ui { if (join) sync.join("a1b23") else sync.create() }
        val request = channel.request()
        assertTrue(request.url.isHttps)
        assertNull(request.url.query)
        channel.listener.onOpen(channel, Response.Builder().request(request)
            .protocol(Protocol.HTTP_1_1).code(101).message("Switching Protocols").build())
        channel.receive("{}")
        ui {
            assertEquals("json", channel.sent.first().getString("protocol"))
            val call = channel.sent.last()
            assertEquals(if (join) "JoinRoom" else "CreateRoom", call.getString("target"))
            val args = call.getJSONArray("arguments")
            assertEquals(if (join) 4 else 3, args.length())
            if (join) assertEquals("A1B23", args.getString(0))
        }
        channel.receive(users,
            """{"type":3,"invocationId":"enter","result":{"isSuccess":true,"data":"A1B23"}}""")
        ui {
            assertTrue(sync.active)
            assertEquals(2, sync.members.size)
            assertEquals(!join, sync.members.first().localCreator)
        }
    }

    @Test fun receivedOverlayIsOnlyMergedAfterConfirmationAndKeepsLocalWords() {
        storage { it.saveKeywords("""["本地"]""".toByteArray()) }
        enter(join = true)
        channel.receive(received.replace("onShieldWordReceived", "onBiliAccountReceived"))
        ui { assertNull(sync.incoming); assertFalse(sync.busy) }
        channel.receive(received)
        await { sync.incoming != null }
        assertEquals(listOf("本地"), storage { it.keywords() })
        ui {
            val ignored = checkNotNull(sync.incoming)
            sync.dismiss()
            sync.merge(ignored)
        }
        assertEquals(listOf("本地"), storage { it.keywords() })
        channel.receive(received)
        await { sync.incoming != null }
        ui { sync.merge(checkNotNull(sync.incoming)) }
        await { !sync.busy }
        assertEquals(setOf("本地", "收到"), storage { it.keywords().toSet() })
    }

    @Test fun sendingRequiresFreshPreviewAndAnExplicitConfirmation() {
        storage { it.saveKeywords("""["待发送"]""".toByteArray()) }
        enter()
        ui { sync.prepare(SyncList.WORDS) }
        await { sync.outgoing != null }
        val stale = ui { checkNotNull(sync.outgoing) }
        channel.receive(users.replace("other", "third"))
        ui {
            assertNull(sync.outgoing)
            sync.send(stale)
            assertEquals(2, channel.sent.size)
            sync.prepare(SyncList.WORDS)
        }
        await { sync.outgoing != null }
        val id = ui {
            val item = checkNotNull(sync.outgoing)
            assertEquals(1, item.count)
            sync.send(item)
            sync.send(item)
            assertTrue(sync.busy)
            assertEquals(3, channel.sent.size)
            val call = channel.sent.last()
            assertEquals("SendShieldWord", call.getString("target"))
            val args = call.getJSONArray("arguments")
            assertEquals(3, args.length())
            assertFalse(args.getBoolean(1))
            assertEquals("待发送", JSONArray(args.getString(2)).getString(0))
            call.getString("invocationId")
        }
        channel.receive("""{"type":3,"invocationId":"$id","result":{"isSuccess":true}}""")
        ui { assertFalse(sync.busy) }
    }

    @Test fun staleSocketAndInvalidMembershipCannotChangeOrSendLists() {
        enter()
        val old = channel
        ui { sync.stop() }
        assertTrue(old.cancelled)
        enter(join = true)
        old.receive(received, """{"type":7}""")
        ui {
            assertTrue(sync.active)
            assertFalse(sync.busy)
            assertNull(sync.incoming)
        }
        channel.receive("""{"type":1,"target":"onUserUpdated","arguments":[[null,null]]}""")
        ui {
            assertFalse(sync.active)
            assertTrue(channel.cancelled)
            assertTrue(sync.members.isEmpty())
        }
        assertTrue(storage { it.keywords() }.isEmpty())
    }
}
