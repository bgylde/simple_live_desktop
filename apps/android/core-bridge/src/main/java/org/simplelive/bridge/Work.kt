package org.simplelive.bridge

import android.os.Handler
import android.os.Looper
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.uniffiEnsureInitialized
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/** 工作线程只持有本次请求，取消和完成由同一把短锁串行化。 */
class RequestSlot(private val create: () -> SiteRequest = { SiteRequest() }) {
    private var current: Job? = null

    private class Job {
        private var request: SiteRequest? = null
        private var cancelled = false

        fun start(create: () -> SiteRequest): SiteRequest? {
            if (synchronized(this) { cancelled }) return null
            // API 24 并发首次构造 RustBuffer 与注册 JNA 方法会互等类初始化。
            // 先从同一入口完成注册，不持有任务锁，遥控器仍可取消。
            uniffiEnsureInitialized()
            if (synchronized(this) { cancelled }) return null
            val next = create()
            synchronized(this) {
                if (!cancelled) {
                    request = next
                    return next
                }
            }
            next.close()
            return null
        }

        @Synchronized fun cancel() {
            cancelled = true
            request?.cancel()
        }

        @Synchronized fun finish() {
            request?.close()
            request = null
        }
    }

    fun cancel() {
        current?.cancel()
        current = null
    }

    fun <T> run(
        work: (SiteRequest) -> T,
        failed: (Throwable) -> Unit,
        discard: (T) -> Unit = {},
        release: () -> Unit = {},
        done: (T) -> Unit
    ) {
        cancel()
        val job = Job()
        current = job
        network.execute {
            val result = try {
                runCatching { work(job.start(create) ?: return@execute) }
            } finally {
                job.finish()
                release()
            }
            main.post {
                if (job !== current) result.onSuccess(discard)
                else {
                    current = null
                    result.fold(done, failed)
                }
            }
        }
    }
}

/** 按屏内顺序分批更新，弱网时前几行不必等待整页请求，遇到限流即停止。 */
class LiveStatus {
    private val slot = RequestSlot()
    private val pending = ArrayDeque<() -> Unit>()
    fun cancel() {
        pending.clear()
        slot.cancel()
    }

    fun refresh(rows: List<RoomInfo>, failed: (Throwable) -> Unit = {}, changed: (List<RoomInfo>) -> Unit) {
        cancel()
        append(rows, failed, changed)
    }

    /** 续载时不打断前一批，也不重复查询已显示的离线房间。每次只回填对应批次。 */
    fun append(rows: List<RoomInfo>, failed: (Throwable) -> Unit, changed: (List<RoomInfo>) -> Unit) {
        val result = rows.toMutableList()
        val groups = rows.indices.filterNot { rows[it].live }.chunked(4).iterator()
        fun next() {
            if (!groups.hasNext()) {
                pending.removeFirst()
                pending.firstOrNull()?.invoke()
                return
            }
            val group = groups.next()
            slot.run({ req ->
                group.map { i ->
                    val room = rows[i]
                    try {
                        val st = req.followStatus(room.site, room.id)
                        room.copy(
                            live = st.live,
                            title = st.title?.takeIf { it.isNotBlank() } ?: room.title,
                            cover = st.cover?.takeIf { it.isNotBlank() } ?: room.cover,
                            online = st.online ?: room.online,
                        )
                    } catch (e: LiveException) {
                        if (e is LiveException.Cancelled || e is LiveException.RateLimited) throw e
                        room
                    }
                }
            }, { error ->
                pending.clear()
                failed(error)
            }) { values ->
                group.forEachIndexed { i, index -> result[index] = values[i] }
                val active = pending.first()
                changed(result.toList())
                if (pending.firstOrNull() === active) next()
            }
        }
        if (!groups.hasNext()) return
        pending.addLast(::next)
        if (pending.size == 1) next()
    }
}

private val main = Handler(Looper.getMainLooper())
private val network = Executors.newFixedThreadPool(4)
private val storage = Executors.newSingleThreadExecutor()

/** UI 与播放器共用一个数据库所有者，队尾释放，不在主线程等待写入。 */
class Library(private val path: String, private val error: (Throwable) -> Unit) {
    private var opened: LiveLibrary? = null
    private val closed = AtomicBoolean()

    fun <T> run(
        work: (LiveLibrary) -> T,
        failed: (Throwable) -> Unit = error,
        discard: (T) -> Unit = {},
        done: (T) -> Unit = {}
    ) {
        if (closed.get()) return
        storage.execute {
            val result = runCatching {
                if (opened == null) uniffiEnsureInitialized()
                work(opened ?: LiveLibrary(path).also { opened = it })
            }
            main.post {
                if (closed.get()) result.onSuccess(discard) else result.fold(done, failed)
            }
        }
    }

    fun close() {
        if (closed.compareAndSet(false, true)) storage.execute { opened?.close() }
    }
}
