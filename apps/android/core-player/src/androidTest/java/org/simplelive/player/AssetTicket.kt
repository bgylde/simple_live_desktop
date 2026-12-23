package org.simplelive.player

import android.content.res.AssetManager
import java.io.InputStream
import java.util.concurrent.atomic.AtomicInteger
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.PlaybackTicket
import uniffi.simple_live_ffi.StreamReader

/** 测试用本地资产票据，模拟原生侧按块读取连续字节。 */
internal class AssetTicket(val assets: AssetManager, val container: String, val selectFiles: (Int) -> List<String>) :
    PlaybackTicket(NoHandle) {
    constructor(assets: AssetManager, files: List<String>, container: String) : this(assets, container, { files })
    val opened = AtomicInteger()
    val released = AtomicInteger()
    var openAsset: (String) -> InputStream = { assets.open(it, AssetManager.ACCESS_STREAMING) }

    override fun reader(index: Int): StreamReader {
        val files = selectFiles(opened.incrementAndGet())
        return object : StreamReader(NoHandle) {
            override fun failureDetail(): String? = null
            @Volatile private var stopped = false
            private var part = 0
            private var stream: InputStream? = null
            override fun open() = container

            override fun read(maxBytes: Int): ByteArray {
                val data = ByteArray(maxBytes.coerceAtMost(65536))
                while (!stopped) {
                    if (stream == null) {
                        if (part == files.size) return ByteArray(0)
                        stream = openAsset(files[part++])
                    }
                    val input = checkNotNull(stream)
                    val size = input.read(data)
                    if (size > 0) return if (size == data.size) data else data.copyOf(size)
                    input.close()
                    stream = null
                }
                throw LiveException.Cancelled()
            }

            override fun cancel() { stopped = true }

            override fun close() {
                stream?.close()
                stream = null
                released.incrementAndGet()
                super.close()
            }
        }
    }
}
