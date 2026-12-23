package org.simplelive.danmaku

import okhttp3.ConnectionSpec
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.TlsVersion
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString
import uniffi.simple_live_ffi.AndroidDouyu
import uniffi.simple_live_ffi.DouyuAction
import java.net.ProtocolException
import java.net.Proxy
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLException

/** 仅代管 WSS。访客注册、准入、心跳、静默超时及重连统一由 Rust 处理。 */
internal class DouyuTransport(
    private val wire: AndroidDouyu,
    private val running: () -> Boolean,
) : Runnable {
    @Volatile private var active = 0L
    private var socket: WebSocket? = null

    override fun run() {
        try {
            val endpoint = wire.endpoint()
            val limit = wire.maxFrame()
            while (running()) {
                val action = wire.nextAction() ?: break
                if (!running()) break
                when (action) {
                    is DouyuAction.Open -> {
                        disconnect()
                        active = action.id
                        if (!endpoint.startsWith("wss://")) {
                            wire.failed(active, 0, true)
                            continue
                        }
                        val request = Request.Builder().url(endpoint).build()
                        socket = client.newWebSocket(request, Receiver(active, limit))
                    }
                    is DouyuAction.Send -> if (active == action.id && socket?.send(action.bytes.toByteString()) != true) {
                        wire.failed(active, 0, false)
                    }
                    is DouyuAction.Close -> if (active == action.id) disconnect()
                }
            }
        } finally {
            disconnect()
            wire.close()
        }
    }

    private fun disconnect() {
        active = 0
        socket?.cancel()
        socket = null
    }

    private inner class Receiver(private val id: Long, private val limit: Int) : WebSocketListener() {
        // 网络回调可能与前一次的取消交错。Rust 也会复核尝试编号。
        private inline fun deliver(action: () -> Unit) {
            if (active != id) return
            try {
                action()
            } catch (_: IllegalStateException) {
                // 订阅刚好关闭。
            }
        }

        override fun onOpen(webSocket: WebSocket, response: Response) = deliver { wire.opened(id) }

        override fun onMessage(webSocket: WebSocket, bytes: ByteString) = deliver {
            if (bytes.size > limit) {
                wire.failed(id, 0, true)
                webSocket.cancel()
            } else {
                wire.binary(id, bytes.toByteArray())
            }
        }

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) = deliver {
            webSocket.close(1000, null)
            wire.closed(id, code)
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) = deliver {
            wire.failed(id, response?.code ?: 0, t is SSLException || t is ProtocolException)
        }
    }

    companion object {
        // 保持 Android 默认 CA 与主机名校验，不接收重定向、代理和明文连接。
        internal val client by lazy {
            val tls = ConnectionSpec.Builder(ConnectionSpec.MODERN_TLS)
                .tlsVersions(TlsVersion.TLS_1_3, TlsVersion.TLS_1_2)
                .build()
            OkHttpClient.Builder()
                .connectionSpecs(listOf(tls))
                .followRedirects(false)
                .followSslRedirects(false)
                .retryOnConnectionFailure(false)
                .proxy(Proxy.NO_PROXY)
                .connectTimeout(8, TimeUnit.SECONDS)
                .readTimeout(8, TimeUnit.SECONDS)
                .writeTimeout(5, TimeUnit.SECONDS)
                .build()
        }
    }
}
