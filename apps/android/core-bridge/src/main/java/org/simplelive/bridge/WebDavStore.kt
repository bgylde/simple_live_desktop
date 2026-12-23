package org.simplelive.bridge

import android.content.Context
import android.os.Handler
import android.os.Looper
import uniffi.simple_live_ffi.DavSyncModeFfi
import uniffi.simple_live_ffi.DavSyncResultFfi
import uniffi.simple_live_ffi.SiteRequest
import java.text.DateFormat
import java.util.Date
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

data class WebDavConfigSnapshot(
    val url: String = "",
    val username: String = "",
    val hasPassword: Boolean = false,
    val autoOnStart: Boolean = false,
    val autoOnChange: Boolean = false,
    val lastSyncAt: Long = 0L,
    val lastSyncSummary: String = "",
) {
    val configured: Boolean get() = url.isNotBlank()
    val isPlainHttp: Boolean get() = url.trimStart().startsWith("http://", ignoreCase = true)

    fun formatLastSync(): String {
        if (lastSyncAt <= 0L) return "暂无"
        val time = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT)
            .format(Date(lastSyncAt))
        return if (lastSyncSummary.isNotBlank()) "$time · $lastSyncSummary" else time
    }
}

/**
 * 手机与 TV 共用的 WebDAV 配置与加密凭据存储。
 * 密码经 AndroidKeyStore AES-256-GCM 加密保存在 noBackupFilesDir；
 * SharedPreferences 仅保存非敏感地址、用户名、自动同步开关及最近同步摘要。
 */
object WebDavStore {
    private const val PREFS_NAME = "simple_live_webdav_v2"
    private const val SECRET_ALIAS = "simple_live_webdav_v2"
    private const val KEY_URL = "url"
    private const val KEY_USER = "username"
    private const val KEY_HAS_PW = "has_password"
    private const val KEY_AUTO_START = "auto_on_start"
    private const val KEY_AUTO_CHANGE = "auto_on_change"
    private const val KEY_LAST_AT = "last_sync_at"
    private const val KEY_LAST_SUMMARY = "last_sync_summary"
    private const val KEY_LAST_SEQ = "last_synced_seq"

    private fun prefs(context: Context) =
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    private fun secretFile(context: Context) =
        AndroidSecretFile(context.applicationContext, SECRET_ALIAS, 1..4096)

    fun load(context: Context): WebDavConfigSnapshot {
        val p = prefs(context)
        return WebDavConfigSnapshot(
            url = p.getString(KEY_URL, "").orEmpty(),
            username = p.getString(KEY_USER, "").orEmpty(),
            hasPassword = p.getBoolean(KEY_HAS_PW, false),
            autoOnStart = p.getBoolean(KEY_AUTO_START, false),
            autoOnChange = p.getBoolean(KEY_AUTO_CHANGE, false),
            lastSyncAt = p.getLong(KEY_LAST_AT, 0L),
            lastSyncSummary = p.getString(KEY_LAST_SUMMARY, "").orEmpty(),
        )
    }

    /** 读取加密密码字节，调用方必须在 finally 中执行 fill(0)。返回 null 表示解密失败。 */
    fun loadPassword(context: Context): ByteArray? {
        val p = prefs(context)
        if (!p.getBoolean(KEY_HAS_PW, false)) return byteArrayOf()
        val file = secretFile(context)
        return try {
            file.load()
        } catch (_: Exception) {
            null
        }
    }

    fun save(context: Context, url: String, username: String, password: ByteArray): Boolean {
        val trimmedUrl = url.trim()
        val trimmedUser = username.trim()
        val hasPw = password.isNotEmpty()
        val ok = if (hasPw) {
            val copy = password.copyOf()
            secretFile(context).store(copy)
        } else {
            secretFile(context).remove()
        }
        if (!ok) return false
        prefs(context).edit()
            .putString(KEY_URL, trimmedUrl)
            .putString(KEY_USER, trimmedUser)
            .putBoolean(KEY_HAS_PW, hasPw)
            .apply()
        return true
    }

    fun setAutoOptions(context: Context, autoOnStart: Boolean, autoOnChange: Boolean) {
        prefs(context).edit()
            .putBoolean(KEY_AUTO_START, autoOnStart)
            .putBoolean(KEY_AUTO_CHANGE, autoOnChange)
            .apply()
    }

    fun recordSync(context: Context, summary: String, localChangeSeq: Long? = null) {
        val editor = prefs(context).edit()
            .putLong(KEY_LAST_AT, System.currentTimeMillis())
            .putString(KEY_LAST_SUMMARY, summary)
        if (localChangeSeq != null) {
            editor.putLong(KEY_LAST_SEQ, localChangeSeq)
        }
        editor.apply()
    }

    fun clear(context: Context) {
        secretFile(context).remove()
        prefs(context).edit().clear().apply()
    }
}

/** 轻量级后台防抖自动同步调度器（8 秒防抖 + 单飞锁）。 */
class WebDavAutoSync(
    private val context: Context,
    private val library: Library,
    private val onSynced: (summary: String, localChanged: Boolean) -> Unit = { _, _ -> },
) {
    private val main = Handler(Looper.getMainLooper())
    private val executor = Executors.newSingleThreadExecutor()
    private val inFlight = AtomicBoolean(false)
    private val pending = Runnable { runNow() }

    fun syncOnStart() {
        val cfg = WebDavStore.load(context)
        if (cfg.configured && cfg.autoOnStart) {
            runNow()
        }
    }

    fun scheduleAfterChange() {
        val cfg = WebDavStore.load(context)
        if (!cfg.configured || !cfg.autoOnChange) return
        main.removeCallbacks(pending)
        main.postDelayed(pending, 8_000L)
    }

    fun stop() {
        main.removeCallbacks(pending)
    }

    private fun runNow() {
        val cfg = WebDavStore.load(context)
        if (!cfg.configured || !inFlight.compareAndSet(false, true)) return
        library.run({ it }, { inFlight.set(false) }) { db ->
            executor.execute {
                val password = WebDavStore.loadPassword(context)
                try {
                    if (password == null) return@execute
                    val req = SiteRequest()
                    try {
                        val result = req.davSync(
                            library = db,
                            address = cfg.url,
                            user = cfg.username,
                            password = password,
                            mode = DavSyncModeFfi.BIDIRECTIONAL,
                            allowReplaceLegacyExtras = false,
                            singleCollection = null,
                        )
                        if (result is DavSyncResultFfi.Synced) {
                            val seq = runCatching { db.localChangeSeq().toLong() }.getOrNull()
                            WebDavStore.recordSync(context, result.report.summary, seq)
                            main.post { onSynced(result.report.summary, result.report.localChanged) }
                        }
                    } finally {
                        req.close()
                    }
                } catch (_: Exception) {
                } finally {
                    password?.fill(0)
                    inFlight.set(false)
                }
            }
        }
    }
}
