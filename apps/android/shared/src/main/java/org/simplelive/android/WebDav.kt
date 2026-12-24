package org.simplelive.android

import android.app.Dialog
import android.content.ActivityNotFoundException
import android.content.pm.PackageManager
import android.content.res.Configuration
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import org.simplelive.bridge.Library
import org.simplelive.bridge.RequestSlot
import org.simplelive.bridge.WebDavStore
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.DavAddressInfo
import uniffi.simple_live_ffi.DavSyncModeFfi
import uniffi.simple_live_ffi.DavSyncResultFfi
import uniffi.simple_live_ffi.ListBackup
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.SiteRequest
import java.nio.CharBuffer

/** 网络始终走同一份 Rust 统一同步引擎。UI 测试可以在此边界替换传输。 */
internal interface DavTransport {
    fun validate(request: SiteRequest, input: String): DavAddressInfo =
        request.davValidateAddress(input)

    fun test(request: SiteRequest, address: String, user: String, secret: ByteArray): DavAddressInfo =
        request.davTestConnection(address, user, secret)

    fun sync(
        request: SiteRequest,
        db: LiveLibrary,
        address: String,
        user: String,
        secret: ByteArray,
        mode: DavSyncModeFfi,
        allowLegacyExtras: Boolean,
    ): DavSyncResultFfi =
        request.davSync(db, address, user, secret, mode, allowLegacyExtras, null)

    fun downloadZip(
        request: SiteRequest,
        address: String,
        user: String,
        secret: ByteArray,
    ): ListBackup =
        request.davDownloadZip(address, user, secret)
}

private object NativeDav : DavTransport

// 部分老款盒子使用普通 UI 模式且没有 Leanback，仅声明电视硬件。
@Suppress("DEPRECATION")
internal fun webDavUsesRemote(uiMode: Int, hasFeature: (String) -> Boolean): Boolean =
    uiMode and Configuration.UI_MODE_TYPE_MASK == Configuration.UI_MODE_TYPE_TELEVISION ||
        hasFeature(PackageManager.FEATURE_LEANBACK) || hasFeature(PackageManager.FEATURE_TELEVISION)

internal class WebDav(
    private val host: ComponentActivity,
    private val library: Library,
    private val transport: DavTransport = NativeDav,
    private val onUploaded: () -> Unit = {},
    private val dialogHost: SyncDialogHost = PlatformSyncDialogHost(host),
    private val onChanged: (Kind?) -> Unit = {},
) {
    private val television = webDavUsesRemote(host.resources.configuration.uiMode, host.packageManager::hasSystemFeature)
    private val request = RequestSlot()
    private var handle: SyncDialogHandle? = null
    internal val visibleDialog: Dialog? get() = handle?.takeIf { it.isShowing }?.dialog
    @Volatile private var generation = 0

    private var saving: ListBackup? = null
    private val create = host.registerForActivityResult(ActivityResultContracts.CreateDocument("application/zip")) { uri ->
        val backup = saving ?: return@registerForActivityResult
        saving = null
        if (uri == null || uri.scheme != "content") {
            backup.close()
            return@registerForActivityResult
        }
        busy("正在保存列表备份…", cancellable = false)
        val token = generation
        request.run({
            checkNotNull(host.contentResolver.openOutputStream(uri, "wt")).use { output ->
                while (true) {
                    if (token != generation) throw LiveException.Cancelled()
                    val bytes = backup.readChunk()
                    if (bytes.isEmpty()) break
                    output.write(bytes)
                }
            }
        }, { finish("保存未完成，请检查所选文件和剩余空间") }, release = { backup.close() }) {
            finish("已保存列表备份")
        }
    }

    init {
        host.lifecycle.addObserver(LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_DESTROY) {
                stop()
                saving?.close()
                saving = null
            }
        })
    }

    private fun present(create: (onDismiss: () -> Unit) -> SyncDialogHandle): SyncDialogHandle {
        val previous = handle
        handle = null
        previous?.dismiss()
        lateinit var next: SyncDialogHandle
        next = create {
            if (handle === next) stop()
        }
        handle = next
        return next
    }

    private fun busy(message: String, cancellable: Boolean = true) {
        present { release ->
            dialogHost.showBusy(
                title = message,
                message = "",
                cancellable = cancellable,
                secure = true,
                onCancel = { stop() },
                onDismiss = release,
            )
        }
    }

    private fun finish(message: String) {
        stop()
        dialogHost.notify(message, long = true)
    }

    private fun failed(error: Throwable) = finish(
        when (error) {
            is LiveException.InvalidInput -> "请填写 HTTPS 地址或内网局域网 HTTP 地址（如 http://192.168.x.x），不含账号、查询参数或片段"
            is LiveException.Forbidden -> "服务拒绝访问或要求重定向，请核对最终地址与凭据"
            is LiveException.Expired -> "远端版本发生冲突，请重试"
            is LiveException.Malformed -> "备份格式不兼容或超过大小限制"
            is LiveException.Storage -> "本机数据暂不可用，请重试"
            else -> "同步未完成，请检查网络和凭据"
        }
    )

    fun menu() = menu(null)

    fun connect() {
        if (host.isFinishing || host.isDestroyed) return
        stop()
        val cfg = WebDavStore.load(host)
        if (cfg.configured) syncNow() else form()
    }

    fun configure() {
        if (host.isFinishing || host.isDestroyed) return
        stop()
        form()
    }

    fun exportZip() {
        if (host.isFinishing || host.isDestroyed) return
        stop()
        save { it.listBackup() }
    }

    fun downloadZip() {
        if (host.isFinishing || host.isDestroyed) return
        stop()
        val cfg = WebDavStore.load(host)
        if (!cfg.configured) return form()
        val secret = WebDavStore.loadPassword(host) ?: return finish("无法解密已保存的 WebDAV 密码，请重新配置")
        busy("正在下载远端备份…")
        val token = generation
        request.run(
            work = { transport.downloadZip(it, cfg.url, cfg.username, secret) },
            failed = { if (token == generation) failed(it) },
            discard = { it.close() },
            release = { secret.fill(0) },
        ) { file ->
            if (token != generation) return@run file.close()
            stop()
            saving = file
            try {
                create.launch("remote_backup.zip")
            } catch (_: ActivityNotFoundException) {
                file.close()
                saving = null
                finish("本机没有文件选择器")
            }
        }
    }

    fun syncNow(mode: DavSyncModeFfi = DavSyncModeFfi.BIDIRECTIONAL, allowLegacyExtras: Boolean = false) {
        if (host.isFinishing || host.isDestroyed) return
        stop()
        val cfg = WebDavStore.load(host)
        if (!cfg.configured) return form()
        val secret = WebDavStore.loadPassword(host) ?: return finish("无法解密已保存的 WebDAV 密码，请重新配置")
        busy(
            when (mode) {
                DavSyncModeFfi.BIDIRECTIONAL -> "正在双向同步…"
                DavSyncModeFfi.PUSH_OVERWRITE -> "正在用本机覆盖云端…"
                DavSyncModeFfi.PULL_OVERWRITE -> "正在用云端覆盖本机…"
            }
        )
        val token = generation
        library.run({ it }, {
            secret.fill(0)
            if (token == generation) failed(it)
        }) { db ->
            if (token != generation) {
                secret.fill(0)
                return@run
            }
            request.run(
                work = { req ->
                    val result = transport.sync(req, db, cfg.url, cfg.username, secret, mode, allowLegacyExtras)
                    val seq = if (result is DavSyncResultFfi.Synced) {
                        runCatching { db.localChangeSeq().toLong() }.getOrNull()
                    } else null
                    result to seq
                },
                failed = { if (token == generation) failed(it) },
                release = { secret.fill(0) },
            ) { (result, seq) ->
                if (token != generation) return@run
                when (result) {
                    is DavSyncResultFfi.Synced -> {
                        WebDavStore.recordSync(host, result.report.summary, seq)
                        if (result.report.remoteChanged) onUploaded()
                        if (result.report.localChanged) onChanged(null)
                        finish(result.report.summary)
                    }
                    is DavSyncResultFfi.NeedsLegacyExtraConfirm -> {
                        present { release ->
                            dialogHost.showConfirm(
                                title = "旧版备份含额外文件",
                                message = result.note,
                                positiveText = "继续并升级",
                                negativeText = "取消",
                                neutralText = "另存远端原件",
                                warning = true,
                                secure = true,
                                onPositive = { syncNow(mode, allowLegacyExtras = true) },
                                onNeutral = { downloadZip() },
                                onDismiss = release,
                            )
                        }
                    }
                }
            }
        }
    }

    fun confirmOverwrite(push: Boolean) {
        if (host.isFinishing || host.isDestroyed) return
        val cfg = WebDavStore.load(host)
        if (!cfg.configured) return form()
        present { release ->
            dialogHost.showConfirm(
                title = if (push) "用本机覆盖云端？" else "用云端覆盖本机？",
                message = if (push) "远端备份将被替换为本机当前数据。"
                else "本机独有记录将被移除（完成后可撤销）。",
                positiveText = "确认覆盖",
                negativeText = "取消",
                danger = true,
                secure = true,
                onPositive = {
                    syncNow(if (push) DavSyncModeFfi.PUSH_OVERWRITE else DavSyncModeFfi.PULL_OVERWRITE, true)
                },
                onDismiss = release,
            )
        }
    }

    fun confirmClear() {
        if (host.isFinishing || host.isDestroyed) return
        present { release ->
            dialogHost.showConfirm(
                title = "清除 WebDAV 配置？",
                message = "仅清除本机保存的地址与加密凭据，远端备份不受影响。",
                positiveText = "清除",
                negativeText = "取消",
                danger = true,
                secure = true,
                onPositive = {
                    WebDavStore.clear(host)
                    onUploaded()
                    finish("已清除 WebDAV 配置")
                },
                onDismiss = release,
            )
        }
    }

    fun menu(parent: (() -> Unit)?) {
        if (host.isFinishing || host.isDestroyed) return
        stop()
        val cfg = WebDavStore.load(host)
        val items = if (cfg.configured) {
            listOf(
                "立即双向同步",
                "用本机覆盖云端",
                "用云端覆盖本机",
                "另存远端列表 ZIP",
                "启动时自动同步：${if (cfg.autoOnStart) "开" else "关"}",
                "变更后自动同步：${if (cfg.autoOnChange) "开" else "关"}",
                "修改 WebDAV 配置",
                "清除 WebDAV 配置",
                "导出本机列表 ZIP",
                "撤销上次同步或导入",
            )
        } else {
            listOf("配置 WebDAV", "导出本机列表 ZIP", "撤销上次同步或导入")
        }
        val menuHandle = present { release ->
            dialogHost.showChoices(
                title = "WebDAV 与备份",
                items = items,
                negativeText = "返回",
                secure = true,
                onSelect = { index ->
                    if (!cfg.configured) {
                        when (index) {
                            0 -> form()
                            1 -> save { it.listBackup() }
                            2 -> confirmUndo()
                        }
                    } else {
                        when (index) {
                            0 -> syncNow()
                            1 -> confirmOverwrite(push = true)
                            2 -> confirmOverwrite(push = false)
                            3 -> downloadZip()
                            4 -> {
                                WebDavStore.setAutoOptions(host, !cfg.autoOnStart, cfg.autoOnChange)
                                onUploaded()
                                dialogHost.notify("已更新启动自动同步")
                            }
                            5 -> {
                                WebDavStore.setAutoOptions(host, cfg.autoOnStart, !cfg.autoOnChange)
                                onUploaded()
                                dialogHost.notify("已更新变更自动同步")
                            }
                            6 -> form()
                            7 -> confirmClear()
                            8 -> save { it.listBackup() }
                            9 -> confirmUndo()
                        }
                    }
                },
                onDismiss = release,
            )
        }
        menuHandle.restoreParentOnCancel(parent) {
            if (handle !== menuHandle) false else {
                stop()
                true
            }
        }
    }

    private fun confirmUndo() {
        present { release ->
            dialogHost.showConfirm(
                title = "撤销上次同步或导入？",
                message = "恢复最近一次同步或列表导入前的本机状态。",
                positiveText = "撤销",
                negativeText = "取消",
                warning = true,
                secure = true,
                onPositive = {
                    busy("正在撤销…", cancellable = false)
                    val token = generation
                    library.run({ it.undo() }, { if (token == generation) failed(it) }) {
                        if (it > 0) onChanged(null)
                        if (token == generation) finish(if (it > 0) "已还原 $it 项" else "没有可还原的记录")
                    }
                },
                onDismiss = release,
            )
        }
    }

    private fun form() {
        val current = WebDavStore.load(host)
        present { release ->
            dialogHost.showWebDavForm(
                initialUrl = current.url,
                initialUser = current.username,
                television = television,
                onValidateAndSubmit = { rawAddress, rawUser, passwordChars, reject ->
                    val address = rawAddress.trim()
                    val name = rawUser.trim()
                    if (address.isEmpty()) {
                        reject(0, "请输入 WebDAV 地址")
                        return@showWebDavForm false
                    }
                    if (name.isEmpty() && passwordChars.isNotEmpty()) {
                        reject(1, "匿名访问请同时清空用户名和密码")
                        return@showWebDavForm false
                    }
                    if (name.isNotEmpty() && passwordChars.isEmpty()) {
                        reject(2, "请输入密码")
                        return@showWebDavForm false
                    }
                    val encoded = Charsets.UTF_8.encode(CharBuffer.wrap(passwordChars))
                    val secret = try {
                        if (encoded.remaining() > 4096) {
                            reject(2, "密码过长")
                            return@showWebDavForm false
                        }
                        ByteArray(encoded.remaining()).also { encoded.get(it) }
                    } finally {
                        if (encoded.hasArray()) encoded.array().fill(0)
                    }
                    testAndSave(address, name, secret)
                    true
                },
                onDismiss = release,
            )
        }
    }

    private fun testAndSave(address: String, user: String, secret: ByteArray) {
        busy("正在验证连接…")
        val token = generation
        request.run(
            work = { req ->
                val info = transport.validate(req, address)
                val tested = transport.test(req, info.normalizedUrl, user, secret)
                if (token != generation) throw LiveException.Cancelled()
                val saved = WebDavStore.save(host, tested.normalizedUrl, user, secret)
                if (!saved) throw LiveException.Storage()
                tested
            },
            failed = { if (token == generation) failed(it) },
            release = { secret.fill(0) },
        ) { info ->
            if (token != generation) return@run
            onUploaded()
            val tip = if (info.isPlainHttp) "已保存（内网明文 HTTP）" else "已连接并加密保存 WebDAV 配置"
            finish(tip)
        }
    }

    private fun save(make: (LiveLibrary) -> ListBackup) {
        busy("正在打包列表…")
        val token = generation
        library.run(make, { if (token == generation) failed(it) }, { it.close() }) { file ->
            if (token != generation) return@run file.close()
            stop()
            saving = file
            try {
                create.launch("backup.zip")
            } catch (_: ActivityNotFoundException) {
                file.close()
                saving = null
                finish("本机没有文件选择器")
            }
        }
    }

    fun stop() {
        generation++
        request.cancel()
        val current = handle
        handle = null
        current?.dismiss()
    }
}
