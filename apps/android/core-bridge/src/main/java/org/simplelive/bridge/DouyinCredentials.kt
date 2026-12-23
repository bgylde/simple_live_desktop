package org.simplelive.bridge

import android.content.Context
import uniffi.simple_live_ffi.DouyinVisitor
import uniffi.simple_live_ffi.douyinClearVisitor
import uniffi.simple_live_ffi.douyinCustomVisitor

/** 与 B 站分离的密钥和文件。只在用户选择“加密保存并使用”时写入。 */
object DouyinCredentials {
    private const val ALIAS = "simple_live_douyin_visitor_v1"
    private var initialized = false
    private var damaged = false

    enum class Status { DEFAULT, CUSTOM, UNAVAILABLE }

    private fun vault(context: Context) = AndroidSecretFile(context, ALIAS, 1..1030)

    fun initialize(context: Context, onError: () -> Unit) {
        RequestSlot().run({ status(context) }, { onError() }) {
            if (it == Status.UNAVAILABLE) onError()
        }
    }

    @Synchronized
    fun status(context: Context): Status {
        if (!initialized) {
            initialized = true
            val file = vault(context)
            try {
                val saved = checkNotNull(file.load())
                if (saved.isNotEmpty()) DouyinVisitor(saved).use { it.apply() }
            } catch (_: Exception) {
                damaged = true
            } finally {
                file.clear()
            }
        }
        return when {
            damaged -> Status.UNAVAILABLE
            douyinCustomVisitor() -> Status.CUSTOM
            else -> Status.DEFAULT
        }
    }

    @Synchronized
    fun save(context: Context, bytes: ByteArray) {
        try {
            DouyinVisitor(bytes).use { visitor ->
                check(vault(context).store(bytes))
                visitor.apply()
                initialized = true
                damaged = false
            }
        } finally {
            bytes.fill(0)
        }
    }

    @Synchronized
    fun clear(context: Context) {
        check(vault(context).remove())
        douyinClearVisitor()
        initialized = true
        damaged = false
    }
}
