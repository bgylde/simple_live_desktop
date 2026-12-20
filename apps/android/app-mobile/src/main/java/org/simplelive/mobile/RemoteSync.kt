package org.simplelive.mobile

import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.compose.runtime.*
import java.util.concurrent.TimeUnit
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONArray
import org.json.JSONObject
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.ImportSummary

internal enum class SyncList(val label: String, val kind: Kind, val suffix: String) {
    FAVORITES("关注", Kind.FAVORITES, "Favorite"),
    HISTORY("历史", Kind.HISTORY, "History"),
    WORDS("屏蔽词", Kind.KEYWORDS, "ShieldWord"),
}

internal class Outgoing(val type: SyncList, val count: Int, val frame: String)
internal class Incoming(val type: SyncList, val summary: ImportSummary)
internal class SyncMember(
    val platform: String, val app: String, val version: String, val shortId: String,
    val creator: Boolean, val localCreator: Boolean,
)

private const val END = '\u001e'
private const val LIFETIME = 600
internal fun syncRoomCode(raw: String) =
    raw.trim().takeIf { it.matches(Regex("[a-zA-Z0-9]{5}")) }?.uppercase()

private val transport by lazy {
    OkHttpClient.Builder().connectTimeout(12, TimeUnit.SECONDS)
        .followRedirects(false).followSslRedirects(false).retryOnConnectionFailure(false).build()
}

private fun invocation(id: String, target: String, args: List<Any>): String =
    JSONObject().put("type", 1).put("invocationId", id).put("target", target)
        .put("arguments", JSONArray(args)).toString() + END

/** 只使用旧端 SyncHub 的 JSON / WebSocket 接口。一个页面同时最多持有一个房间和一个待确认列表。 */
internal class RemoteSync(
    private val library: Library,
    private val notice: (String) -> Unit,
    private val sockets: WebSocket.Factory = transport,
) {
    private val main = Handler(Looper.getMainLooper())
    private var socket: WebSocket? = null
    private var started = 0L
    private var lastEvent = 0L
    private var revision = 0
    private var sentAt = 0L
    private var sequence = 0
    var active by mutableStateOf(false)
        private set
    var room by mutableStateOf("")
        private set
    var members by mutableStateOf<List<SyncMember>>(emptyList())
        private set
    var remaining by mutableIntStateOf(LIFETIME)
        private set
    var busy by mutableStateOf(false)
        private set
    var incoming by mutableStateOf<Incoming?>(null)
        private set
    var outgoing by mutableStateOf<Outgoing?>(null)
        private set

    private val tick = object : Runnable {
        override fun run() {
            val channel = socket ?: return
            val now = SystemClock.elapsedRealtime()
            val elapsed = ((now - started) / 1000).toInt()
            remaining = LIFETIME - elapsed
            when {
                remaining <= 0 -> return stop("同步时间已到")
                room.isEmpty() && elapsed >= 20 -> return stop("连接超时，请稍后重试")
                now - lastEvent > 45_000 -> return stop("同步连接已断开")
                sentAt != 0L && now - sentAt > 30_000 -> return stop("发送超时，请核对另一台设备")
                elapsed % 12 == 0 -> channel.send("""{"type":6}""" + END)
            }
            main.postDelayed(this, 1000)
        }
    }

    fun stop(reason: String = "") {
        main.removeCallbacks(tick)
        val old = socket
        socket = null
        old?.cancel()
        active = false
        members = emptyList()
        room = ""
        busy = false
        sentAt = 0
        dismiss()
        if (reason.isNotEmpty()) notice(reason)
    }

    fun dismiss() {
        outgoing = null
        incoming?.summary?.plan?.close()
        incoming = null
    }

    fun create() = connect(null)

    fun join(input: String) {
        val code = syncRoomCode(input) ?: return notice("请输入 5 位房间号")
        connect(code)
    }

    private fun connect(code: String?) {
        if (active) return
        remaining = LIFETIME
        active = true
        started = SystemClock.elapsedRealtime()
        lastEvent = started
        // 直接使用 WebSocket 传输。房间号只出现在已连接的消息中，不进入路径和查询参数。
        val request = Request.Builder().url("wss://sync1.nsapps.cn/sync").build()
        socket = sockets.newWebSocket(request, object : WebSocketListener() {
            private var greeted = false

            override fun onOpen(webSocket: WebSocket, response: Response) {
                main.post {
                    if (webSocket === socket) webSocket.send("""{"protocol":"json","version":1}""" + END)
                }
            }

            private fun broken(ws: WebSocket) = main.post {
                if (ws === socket) stop("同步连接已断开，请检查网络或稍后重试")
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                broken(webSocket)
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                broken(webSocket)
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                try {
                    require(text.length <= 512 * 1024 && text.endsWith(END))
                    for (body in text.splitToSequence(END).filter { it.isNotBlank() }) {
                        val event = JSONObject(body)
                        if (!greeted) {
                            require(!event.has("error") && !event.has("type"))
                            greeted = true
                            val appInfo = listOf("Simple Live", "android", BuildConfig.VERSION_NAME)
                            val call = if (code == null) invocation("enter", "CreateRoom", appInfo)
                                else invocation("enter", "JoinRoom", listOf(code) + appInfo)
                            main.post {
                                if (webSocket === socket && !webSocket.send(call)) stop("连接失败")
                            }
                        } else main.post {
                            if (webSocket === socket) handle(webSocket, code, event)
                        }
                    }
                } catch (_: Exception) {
                    broken(webSocket)
                }
            }
        })
        main.postDelayed(tick, 1000)
    }

    private fun handle(channel: WebSocket, code: String?, event: JSONObject) {
        lastEvent = SystemClock.elapsedRealtime()
        when (event.optInt("type")) {
            7 -> stop("同步连接已关闭")
            3 -> {
                val result = event.optJSONObject("result")
                val ok = result?.optBoolean("isSuccess") == true
                when (event.optString("invocationId")) {
                    "enter" -> {
                        val assigned = code ?: syncRoomCode(result?.optString("data").orEmpty())
                        if (!ok || assigned == null) stop("无法创建或加入房间，请核对房间号")
                        else room = assigned
                    }
                    "send$sequence" -> if (sentAt != 0L) {
                        sentAt = 0
                        busy = false
                        notice(if (ok) "列表已发送，请在对方设备核对" else "发送失败")
                    }
                }
            }
            1 -> {
                val args = event.optJSONArray("arguments")
                when (val target = event.optString("target")) {
                    "onRoomDestroyed" -> stop("创建者已关闭房间")
                    "onUserUpdated" -> {
                        // 成员无法核实时必须丢弃旧预览，不能继续按之前的名单发送。
                        val users = args?.optJSONArray(0)
                        if (users == null || users.length() !in 1..32) return stop("房间成员数量异常")
                        val updated = List(users.length()) { i ->
                            val user = users.optJSONObject(i) ?: return stop("无法核对房间成员")
                            fun label(key: String) = (user.opt(key) as? String).orEmpty().take(24)
                                .filter { it.isLetterOrDigit() || it in " ._-" }.trim()
                            val id = label("shortId").take(5)
                            if (id.isBlank()) return stop("无法核对房间成员")
                            val creator = user.optBoolean("isCreator")
                            // 直接连接不返回本机 connectionId。只有房间创建者身份可以确定。
                            SyncMember(label("platform"), label("app"), label("version"),
                                id, creator, code == null && creator)
                        }
                        revision++
                        if (outgoing != null || incoming != null) {
                            dismiss()
                            notice("房间成员已变化，请核对后重新发送")
                        }
                        members = updated
                    }
                    else -> {
                        val type = SyncList.entries.firstOrNull { target == "on${it.suffix}Received" } ?: return
                        // 忽略远端的覆盖建议，只提供本机预览后的合并。账号等其他事件直接丢弃。
                        if (room.isEmpty() || members.size < 2 || args == null || args.opt(0) !is Boolean) return
                        val content = args.opt(1) as? String ?: return
                        if (busy || incoming != null || outgoing != null) {
                            notice("请先处理当前列表，再请对方重发")
                            return
                        }
                        busy = true
                        val current = revision
                        library.run({ it.preview(type.kind, content.toByteArray()) }, {
                            if (channel === socket) {
                                busy = false
                                notice("收到的列表无法预览")
                            }
                        }, { it.plan.close() }) { summary ->
                            if (channel !== socket) summary.plan.close() else {
                                busy = false
                                if (revision == current) incoming = Incoming(type, summary)
                                else {
                                    summary.plan.close()
                                    notice("房间成员已变化，请核对后重新发送")
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fun merge(item: Incoming) {
        if (incoming !== item || !active) return
        val channel = socket ?: return
        incoming = null
        busy = true
        library.run({ db -> item.summary.plan.use { db.merge(it) } }, {
            if (channel === socket) busy = false
            notice("合并失败，请重新发送并预览")
        }) {
            if (channel === socket) busy = false
            notice("已合并 $it 项")
        }
    }

    fun prepare(type: SyncList) {
        val channel = socket ?: return
        if (room.isEmpty() || members.size < 2 || busy || outgoing != null || incoming != null) return
        val current = revision
        val id = room
        val callId = "send${++sequence}"
        busy = true
        library.run({ db ->
            val data = db.exportList(type.kind)
            if (data.size > 32 * 1024) return@run null
            val content = data.decodeToString()
            val count = JSONArray(content).length()
            val frame = invocation(callId, "Send${type.suffix}", listOf(id, false, content))
            // 旧版 SyncHub 未提高单条消息上限。过大时保留完整数据，改走文件或局域网。
            if (frame.toByteArray().size > 32 * 1024) null else Outgoing(type, count, frame)
        }, {
            if (channel === socket) {
                busy = false
                notice("无法读取本机列表")
            }
        }) { item ->
            if (channel === socket) {
                busy = false
                when {
                    current != revision -> notice("房间成员已变化，请重新选择")
                    item == null -> notice("列表较大，请改用局域网或 WebDAV")
                    item.count == 0 -> notice("本机列表为空")
                    else -> outgoing = item
                }
            }
        }
    }

    fun send(item: Outgoing) {
        if (outgoing !== item || !active) return
        outgoing = null
        if (socket?.send(item.frame) != true) return stop("发送失败，请重新连接")
        busy = true
        sentAt = SystemClock.elapsedRealtime()
    }
}
