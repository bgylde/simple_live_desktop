package org.simplelive.bridge

import android.content.Context
import android.os.Handler
import android.os.Looper
import uniffi.simple_live_ffi.AccountSnapshot
import uniffi.simple_live_ffi.AccountStateKind
import uniffi.simple_live_ffi.AccountVault
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.PendingLanAccount
import uniffi.simple_live_ffi.QrCodeData
import uniffi.simple_live_ffi.QrPollStatus
import uniffi.simple_live_ffi.accountWebConfig
import uniffi.simple_live_ffi.QrSession
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.accountSignOut
import uniffi.simple_live_ffi.accountSnapshot
import uniffi.simple_live_ffi.uniffiEnsureInitialized
import java.nio.ByteBuffer
import java.util.concurrent.CopyOnWriteArraySet
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * 统一四平台账号存储与生命周期协调器。
 * 登录即加密保存（AndroidKeyStore AES-256-GCM，存于 noBackupFilesDir），
 * 启动后后台自动迁移旧版 v1 凭据并并发恢复/校验全部已保存平台。
 * SharedPreferences 仅保存非敏感元数据（是否已保存、缓存展示昵称）。
 */
object AccountStore {
    val SITES: List<String> = listOf("bilibili", "douyu", "huya", "douyin")

    private const val PREFS_NAME = "simple_live_accounts_meta"
    private const val LEGACY_BILI_ALIAS = "simple_live_bili_v1"
    private const val LEGACY_DOUYIN_ALIAS = "simple_live_douyin_visitor_v1"

    private val main = Handler(Looper.getMainLooper())
    private val worker = Executors.newFixedThreadPool(4)
    private val initialized = AtomicBoolean(false)
    private val listeners = CopyOnWriteArraySet<(List<AccountSnapshot>) -> Unit>()

    @Volatile
    private var cached: List<AccountSnapshot> = SITES.map { site ->
        AccountSnapshot(
            site = site,
            displayName = null,
            userId = null,
            visitorOnly = false,
            state = AccountStateKind.LOGGED_OUT,
            verifiedAt = 0L,
        )
    }

    private fun prefs(context: Context) =
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    private fun savedKey(site: String) = "saved_$site"
    private fun nameKey(site: String) = "name_$site"

    private fun v2Alias(site: String) = "simple_live_acct_v2_$site"
    private fun v2File(context: Context, site: String) =
        AndroidSecretFile(context.applicationContext, v2Alias(site), 1..16384)

    private fun legacyFile(context: Context, site: String): AndroidSecretFile? = when (site) {
        "bilibili" -> AndroidSecretFile(context.applicationContext, LEGACY_BILI_ALIAS, 9..2056)
        "douyin" -> AndroidSecretFile(context.applicationContext, LEGACY_DOUYIN_ALIAS, 1..1030)
        else -> null
    }

    private fun hasV2File(context: Context, site: String): Boolean =
        context.applicationContext.noBackupFilesDir.resolve(v2Alias(site)).isFile

    private fun hasLegacyFile(context: Context, site: String): Boolean {
        val alias = when (site) {
            "bilibili" -> LEGACY_BILI_ALIAS
            "douyin" -> LEGACY_DOUYIN_ALIAS
            else -> return false
        }
        return context.applicationContext.noBackupFilesDir.resolve(alias).isFile
    }

    private fun createVault(context: Context): AndroidAccountVault =
        AndroidAccountVault(context.applicationContext)

    private class AndroidAccountVault(private val app: Context) : AccountVault {
        private val files = mutableMapOf<String, AndroidSecretFile>()

        @Synchronized
        private fun fileFor(site: String): AndroidSecretFile? {
            if (site !in SITES) return null
            return files.getOrPut(site) { AndroidSecretFile(app, v2Alias(site), 1..16384) }
        }

        override fun load(site: String): ByteArray? = fileFor(site)?.load()

        override fun store(site: String, secret: ByteArray): Boolean =
            fileFor(site)?.store(secret) ?: false

        override fun remove(site: String): Boolean {
            val file = fileFor(site) ?: return false
            val removed = file.remove()
            val legacyRemoved = when (site) {
                "bilibili" -> AndroidSecretFile(app, LEGACY_BILI_ALIAS, 9..2056).remove()
                "douyin" -> AndroidSecretFile(app, LEGACY_DOUYIN_ALIAS, 1..1030).remove()
                else -> true
            }
            return removed && legacyRemoved
        }

        @Synchronized
        fun clear() {
            files.values.forEach { it.clear() }
            files.clear()
        }
    }

    private fun saveMeta(context: Context, snapshot: AccountSnapshot) {
        val editor = prefs(context).edit()
        when (snapshot.state) {
            AccountStateKind.AUTHENTICATED -> {
                editor.putBoolean(savedKey(snapshot.site), true)
                editor.putString(nameKey(snapshot.site), snapshot.displayName.orEmpty())
            }
            AccountStateKind.LOGGED_OUT -> {
                editor.putBoolean(savedKey(snapshot.site), false)
                editor.remove(nameKey(snapshot.site))
            }
            else -> {
                snapshot.displayName?.takeIf { it.isNotBlank() }?.let {
                    editor.putString(nameKey(snapshot.site), it)
                }
            }
        }
        editor.apply()
    }

    private fun cachedName(context: Context, site: String): String? =
        prefs(context).getString(nameKey(site), null)?.takeIf { it.isNotBlank() }

    // 各站点并发恢复，单站完成时不能覆盖其他站点尚未进入 Rust 的核验状态。
    @Synchronized
    private fun publish(snapshot: AccountSnapshot) {
        cached = cached.map { if (it.site == snapshot.site) snapshot else it }
        main.post { listeners.forEach { it(cached) } }
    }

    fun snapshots(): List<AccountSnapshot> = cached

    fun snapshot(site: String): AccountSnapshot =
        cached.firstOrNull { it.site == site } ?: AccountSnapshot(
            site = site,
            displayName = null,
            userId = null,
            visitorOnly = false,
            state = AccountStateKind.LOGGED_OUT,
            verifiedAt = 0L,
        )

    fun addListener(listener: (List<AccountSnapshot>) -> Unit) {
        listeners.add(listener)
        listener(cached)
    }

    fun removeListener(listener: (List<AccountSnapshot>) -> Unit) {
        listeners.remove(listener)
    }

    /** 应用启动时调用一次，后台并发迁移旧 v1 并恢复校验已保存账号。 */
    fun initialize(context: Context) {
        if (!initialized.compareAndSet(false, true)) return
        val app = context.applicationContext
        for (site in SITES) {
            if (shouldRestore(app, site)) {
                startRestore(app, site)
            }
        }
    }

    /** 账号页恢复前台时静默重试待重新验证或存储暂不可用的平台。 */
    fun retryPending(context: Context) {
        val app = context.applicationContext
        for (site in SITES) {
            val state = snapshot(site).state
            val retry = state == AccountStateKind.PENDING_RETRY ||
                state == AccountStateKind.STORAGE_UNAVAILABLE
            if (retry && shouldRestore(app, site)) {
                startRestore(app, site)
            }
        }
    }

    private fun startRestore(app: Context, site: String) {
        updateLocalState(site, cachedName(app, site), AccountStateKind.VERIFYING)
        worker.execute { restoreSite(app, site) }
    }

    private fun shouldRestore(app: Context, site: String): Boolean =
        prefs(app).getBoolean(savedKey(site), false) ||
            hasV2File(app, site) ||
            hasLegacyFile(app, site)

    private fun decodeLegacyBiliBytes(raw: ByteArray): ByteArray? {
        if (raw.size <= 8) return null
        val mid = ByteBuffer.wrap(raw, 0, 8).long
        if (mid <= 0L) return null
        val ticket = raw.copyOfRange(8, raw.size)
        return try {
            val text = "SESSDATA=${String(ticket, Charsets.UTF_8)}; DedeUserID=$mid"
            text.toByteArray(Charsets.UTF_8)
        } finally {
            ticket.fill(0)
        }
    }

    private fun restoreSite(app: Context, site: String) {
        uniffiEnsureInitialized()
        val vault = createVault(app)
        val cachedName = cachedName(app, site)
        try {
            if (!hasV2File(app, site) && hasLegacyFile(app, site)) {
                val legacy = legacyFile(app, site) ?: return
                val raw = try {
                    legacy.load()
                } finally {
                    legacy.clear()
                }
                if (raw == null) {
                    updateLocalState(site, cachedName, AccountStateKind.STORAGE_UNAVAILABLE)
                    return
                }
                if (raw.isEmpty()) {
                    updateLocalState(site, null, AccountStateKind.LOGGED_OUT)
                    return
                }
                val cookieBytes = try {
                    when (site) {
                        "bilibili" -> decodeLegacyBiliBytes(raw)
                        "douyin" -> raw.copyOf()
                        else -> null
                    }
                } finally {
                    raw.fill(0)
                }
                if (cookieBytes == null) {
                    updateLocalState(site, cachedName, AccountStateKind.EXPIRED)
                    return
                }
                try {
                    SiteRequest().use { req ->
                        val snap = req.accountLoginCookie(site, cookieBytes, vault)
                        saveMeta(app, snap)
                        // 仅在 v2 加密保存与校验都成功后删除旧 v1 文件。
                        if (snap.state == AccountStateKind.AUTHENTICATED) {
                            legacy.remove()
                        }
                    }
                    publish(accountSnapshot(site))
                } catch (err: Throwable) {
                    val state = when (err) {
                        is LiveException.Expired -> AccountStateKind.EXPIRED
                        is LiveException.Storage -> AccountStateKind.STORAGE_UNAVAILABLE
                        else -> AccountStateKind.PENDING_RETRY
                    }
                    updateLocalState(site, cachedName, state)
                } finally {
                    cookieBytes.fill(0)
                }
                return
            }

            SiteRequest().use { req ->
                val snap = req.accountRestore(site, vault, cachedName)
                saveMeta(app, snap)
                publish(snap)
            }
        } catch (_: Throwable) {
            updateLocalState(site, cachedName, AccountStateKind.PENDING_RETRY)
        } finally {
            vault.clear()
        }
    }

    private fun updateLocalState(site: String, cachedName: String?, state: AccountStateKind) {
        publish(snapshot(site).copy(displayName = cachedName, state = state))
    }

    fun loginCookie(
        context: Context,
        request: SiteRequest,
        site: String,
        cookie: ByteArray,
    ): AccountSnapshot {
        val app = context.applicationContext
        val vault = createVault(app)
        return try {
            val snap = request.accountLoginCookie(site, cookie, vault)
            saveMeta(app, snap)
            publish(snap)
            snap
        } finally {
            cookie.fill(0)
            vault.clear()
        }
    }

    fun supportsNativeQr(site: String): Boolean =
        runCatching { accountWebConfig(site).nativeQr }.getOrDefault(false)

    fun beginQr(request: SiteRequest, site: String): QrCodeData =
        request.accountQrBegin(site)

    fun pollQr(
        context: Context,
        request: SiteRequest,
        session: QrSession,
        site: String,
    ): QrPollStatus {
        val app = context.applicationContext
        val vault = createVault(app)
        return try {
            val status = request.accountQrPoll(session, vault)
            if (status == QrPollStatus.CONFIRMED) {
                val snap = accountSnapshot(site)
                saveMeta(app, snap)
                publish(snap)
            }
            status
        } finally {
            vault.clear()
        }
    }

    fun verify(context: Context, request: SiteRequest, site: String): AccountSnapshot {
        val app = context.applicationContext
        val vault = createVault(app)
        return try {
            val snap = request.accountVerify(site, vault, cachedName(app, site))
            saveMeta(app, snap)
            publish(snap)
            snap
        } finally {
            vault.clear()
        }
    }

    fun acceptLanAccount(context: Context, pending: PendingLanAccount): AccountSnapshot {
        val app = context.applicationContext
        val vault = createVault(app)
        return try {
            val snap = pending.acceptAndSave(vault)
            saveMeta(app, snap)
            publish(snap)
            snap
        } finally {
            vault.clear()
        }
    }

    fun signOut(context: Context, site: String) {
        val app = context.applicationContext
        val vault = createVault(app)
        try {
            accountSignOut(site, vault)
            prefs(app).edit()
                .putBoolean(savedKey(site), false)
                .remove(nameKey(site))
                .apply()
            publish(accountSnapshot(site))
        } finally {
            vault.clear()
        }
    }

    fun hasSavedFile(context: Context, site: String): Boolean =
        hasV2File(context, site) || hasLegacyFile(context, site)

    /** 仅用于测试清理。 */
    fun clearForTest(context: Context, site: String) {
        v2File(context, site).remove()
        legacyFile(context, site)?.remove()
        prefs(context).edit()
            .putBoolean(savedKey(site), false)
            .remove(nameKey(site))
            .apply()
        publish(accountSnapshot(site))
    }
}
