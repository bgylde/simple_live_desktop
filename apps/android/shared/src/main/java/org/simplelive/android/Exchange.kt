package org.simplelive.android

import android.app.Dialog
import android.content.ActivityNotFoundException
import android.net.Uri
import android.os.CancellationSignal
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import org.simplelive.bridge.AccountStore
import org.simplelive.bridge.Library
import org.simplelive.bridge.RequestSlot
import org.simplelive.bridge.WebDavStore
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.ImportSummary
import uniffi.simple_live_ffi.LanAccount
import uniffi.simple_live_ffi.LanBiliAccount
import uniffi.simple_live_ffi.LanWebDavConfig
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.ZipImport
import java.io.InputStream

internal class Exchange(
    private val host: ComponentActivity,
    private val library: Library,
    private val onChanged: (Kind?) -> Unit = {},
    private val onWebDavUpdated: () -> Unit = {},
    private val dialogHost: SyncDialogHost = PlatformSyncDialogHost(host),
) {
    private val request = RequestSlot()
    private val lists = linkedMapOf(
        Kind.FAVORITES to "关注",
        Kind.HISTORY to "历史",
        Kind.KEYWORDS to "屏蔽词",
        Kind.TAGS to "分组",
    )
    private var importing: Kind? = null
    private var document: JsonDocument? = null
    @Volatile private var generation = 0
    private var pending: SyncDialogHandle? = null
    private var reviewDialog: SyncDialogHandle? = null
    internal val visibleDialog: Dialog? get() = (reviewDialog ?: pending)?.takeIf { it.isShowing }?.dialog
    private var reading = false

    private val zipPicker = host.registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            if (uri.scheme == "content") openZip(uri)
            else dialogHost.notify("请从系统文件选择器选择 ZIP 备份")
        }
    }
    private val picker = host.registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        val kind = importing ?: return@registerForActivityResult
        importing = null
        if (uri == null) return@registerForActivityResult
        if (uri.scheme != "content") {
            dialogHost.notify("请从系统文件选择器选择 JSON 文件")
            return@registerForActivityResult
        }
        val resolver = host.contentResolver
        openJson(kind) { signal ->
            val descriptor = checkNotNull(resolver.openAssetFileDescriptor(uri, "r", signal))
            try {
                descriptor.createInputStream()
            } catch (error: Throwable) {
                descriptor.close()
                throw error
            }
        }
    }

    private fun closeReview() {
        val current = reviewDialog
        reviewDialog = null
        current?.dismiss()
    }

    private fun replacePending(create: (onDismiss: () -> Unit) -> SyncDialogHandle): SyncDialogHandle {
        closeReview()
        pending?.dismiss()
        lateinit var handle: SyncDialogHandle
        handle = create {
            if (pending === handle) pending = null
        }
        pending = handle
        return handle
    }

    internal fun openJson(kind: Kind, open: (CancellationSignal) -> InputStream) {
        if (host.isFinishing || host.isDestroyed) return
        val token = ++generation
        val signal = CancellationSignal()
        val job = JsonDocument(signal::cancel)
        document?.cancel()
        document = job
        fun cancelJob() {
            if (document === job) {
                document = null
                job.cancel()
                if (token == generation) request.cancel()
            }
        }
        val loading = replacePending { release ->
            dialogHost.showBusy(
                title = "正在检查 JSON 列表",
                message = "正在读取并核验数据格式…",
                cancellable = true,
                onCancel = ::cancelJob,
            ) {
                release()
                cancelJob()
            }
        }
        fun current() = document === job && token == generation && pending === loading &&
            loading.isShowing && !host.isFinishing && !host.isDestroyed
        fun failed(error: Throwable) {
            if (!current()) return
            document = null
            loading.dismiss()
            dialogHost.notify(if (error is JsonDocument.TooLarge) "JSON 列表超过 8 MiB" else "无法读取列表，请检查 JSON 格式和大小")
        }

        request.run({ job.read { open(signal) } }, ::failed) { data ->
            if (!current()) return@run
            library.run({ db ->
                job.checkActive()
                db.preview(kind, data)
            }, ::failed, { it.plan.close() }) { summary ->
                if (current()) {
                    document = null
                    preview(summary)
                } else summary.plan.close()
            }
        }
    }

    fun menu() = localMenu(null, null)

    fun localMenu(parent: (() -> Unit)?, openSync: (() -> Unit)? = null) {
        stop()
        val labels = buildList {
            if (openSync != null) add("打开「同步」页面")
            add("从 JSON 文件导入")
            add("从 ZIP 备份导入")
            add("撤销上次同步或导入")
        }
        val menu = replacePending { release ->
            dialogHost.showChoices(
                title = "同步与导入",
                items = labels,
                negativeText = "返回",
                onSelect = { index ->
                    val adjusted = if (openSync != null) index else index + 1
                    when (adjusted) {
                        0 -> openSync?.invoke()
                        1 -> importJson()
                        2 -> importZip()
                        3 -> confirmUndo()
                    }
                },
                onDismiss = release,
            )
        }
        menu.restoreParentOnCancel(parent) {
            if (pending !== menu) false else {
                stop()
                true
            }
        }
    }

    fun importJson() = select { kind ->
        importing = kind
        try {
            picker.launch(arrayOf("application/json", "text/plain", "application/octet-stream"))
        } catch (_: ActivityNotFoundException) {
            importing = null
            dialogHost.notify("本机没有文件选择器，请使用局域网接收")
        }
    }

    fun importZip() {
        try {
            zipPicker.launch(arrayOf("application/zip", "application/x-zip-compressed", "application/octet-stream"))
        } catch (_: ActivityNotFoundException) {
            dialogHost.notify("本机没有文件选择器，请使用局域网接收")
        }
    }

    fun confirmUndo() {
        replacePending { release ->
            dialogHost.showConfirm(
                title = "撤销最近一次列表更改？",
                message = "只撤销最近一次导入或屏蔽词保存。之后单独编辑过的记录会保留。",
                positiveText = "撤销",
                negativeText = "取消",
                warning = true,
                onPositive = {
                    library.run({ db -> db.undo() }) { n ->
                        if (n > 0) onChanged(null)
                        dialogHost.notify(if (n == 0) "没有可恢复的记录" else "已还原 $n 项")
                    }
                },
                onDismiss = release,
            )
        }.focusNegative()
    }

    private fun openZip(uri: Uri) {
        val token = ++generation
        val loading = replacePending { release ->
            dialogHost.showBusy(
                title = "正在检查 ZIP 备份",
                message = "正在读取归档内容…",
                cancellable = true,
                onCancel = { stop() },
                onDismiss = release,
            )
        }
        request.run({
            val archive = ZipImport()
            try {
                checkNotNull(host.contentResolver.openInputStream(uri)).use { stream ->
                    val chunk = ByteArray(64 * 1024)
                    while (true) {
                        if (token != generation) throw LiveException.Cancelled()
                        val n = stream.read(chunk)
                        if (n < 0) break
                        archive.append(if (n == chunk.size) chunk else chunk.copyOf(n))
                    }
                }
                archive to archive.finish()
            } catch (error: Throwable) {
                archive.close()
                throw error
            }
        }, {
            loading.dismiss()
            dialogHost.notify(if (it is LiveException.InvalidInput) "ZIP 备份超过 32 MiB" else "无法读取 ZIP，请检查备份格式和大小")
        }, { it.first.close() }) { (archive, choices) ->
            if (token != generation || !loading.isShowing) return@run archive.close()
            val options = listOf("一键合并全部（推荐，可一次撤销）") + choices.map { "仅预览${lists.getValue(it)}" }
            var selected = false
            replacePending { release ->
                dialogHost.showChoices(
                    title = "ZIP 备份 · 跳过账号和设置",
                    items = options,
                    negativeText = "取消",
                    onSelect = { index ->
                        selected = true
                        if (index == 0) {
                            library.run({ db -> archive.use { it.applyAll(db, false) } }, {
                                archive.close()
                                if (token == generation) dialogHost.notify("ZIP 合并失败，未写入")
                            }) { report ->
                                if (token == generation) {
                                    if (report.localChanged) onChanged(null)
                                    dialogHost.notify(report.summary)
                                }
                            }
                        } else {
                            val choice = choices[index - 1]
                            library.run({ db -> archive.use { it.preview(db, choice) } }, {
                                archive.close()
                                if (token == generation) dialogHost.notify("所选列表格式无效，未写入")
                            }, { it.plan.close() }) {
                                if (token == generation) preview(it, fromZip = true) else it.plan.close()
                            }
                        }
                    },
                    onDismiss = {
                        release()
                        if (!selected) archive.close()
                    },
                )
            }
        }
    }

    private fun select(action: (Kind) -> Unit) {
        replacePending { release ->
            dialogHost.showChoices(
                title = "选择列表",
                items = lists.values.toList(),
                negativeText = "返回",
                onSelect = { action(lists.keys.elementAt(it)) },
                onDismiss = release,
            )
        }
    }

    internal fun preview(summary: ImportSummary, fromZip: Boolean = false) {
        var applying = false
        val title = if (summary.collection == Kind.FAVORITES && summary.tagCount != null) "关注与分组" else lists.getValue(summary.collection)
        val preview = ImportPreview(summary)
        val prefix = buildString {
            val source = if (fromZip) "ZIP 备份" else "JSON 文件"
            appendLine(summary.sourceIp?.let { "来自 $it，请核对发送设备。" } ?: "来自本机选择的 $source。")
            if (fromZip && summary.collection == Kind.FAVORITES && summary.tagCount == null)
                appendLine("保留关注自带分组，不附带独立分组表。")
            if (summary.requestedOverlay) appendLine("对方建议覆盖，未自动写入。")
        }
        lateinit var window: SyncDialogHandle
        window = replacePending { release ->
            dialogHost.showImportPreview(
                title = "$title · 导入预览",
                prefix = prefix,
                summary = summary,
                preview = preview,
                onMerge = if (preview.merge) {
                    {
                        if (pending === window && reviewDialog == null && !applying) {
                            applying = true
                            write(summary.collection) { db -> summary.plan.use { db.merge(it) } }
                        }
                    }
                } else null,
                onReplace = preview.confirmation?.let {
                    { warning ->
                        if (pending === window && !applying) confirmReplace(summary, title, warning)
                    }
                },
                onReview = preview.extraRows?.let { rows ->
                    {
                        if (window.isShowing && reviewDialog == null) {
                            lateinit var sheet: SyncDialogHandle
                            sheet = dialogHost.showReviewRows(window, rows) {
                                if (reviewDialog === sheet) {
                                    reviewDialog = null
                                    if (window.isShowing) window.focusNegative()
                                }
                            }
                            reviewDialog = sheet
                        }
                    }
                },
                onDismiss = {
                    release()
                    if (!applying) summary.plan.close()
                },
            )
        }
        window.focusNegative()
    }

    private fun confirmReplace(summary: ImportSummary, title: String, warning: String) {
        val plan = runCatching { summary.plan.prepareReplacement() }.getOrElse {
            return dialogHost.notify("无法覆盖，请重新预览")
        }
        var accepted = false
        lateinit var handle: SyncDialogHandle
        handle = replacePending { release ->
            dialogHost.showConfirm(
                title = "确认覆盖$title？",
                message = warning,
                positiveText = "确认覆盖",
                negativeText = "取消",
                danger = true,
                onPositive = {
                    if (pending === handle && !accepted) {
                        accepted = true
                        write(summary.collection) { db -> plan.use { db.replace(it) } }
                    }
                },
                onDismiss = {
                    release()
                    if (!accepted) plan.close()
                },
            )
        }
        handle.focusNegative()
    }

    private fun write(collection: Kind, apply: (LiveLibrary) -> Int) {
        library.run(apply, { dialogHost.notify("写入失败或本机数据已改变，请重新预览") }) {
            if (it > 0) onChanged(collection)
            dialogHost.notify(if (it == 0) "没有需要更改的记录" else "已更新 $it 项")
        }
    }

    /** 收到局域网哔哩哔哩账号后先核验，再由用户显式确认切换。窗口启用防截屏保护。 */
    internal fun confirmBiliAccount(account: LanBiliAccount, onAccepted: () -> Unit = {}) {
        if (host.isFinishing || host.isDestroyed) {
            account.close()
            return
        }
        val source = runCatching { account.sourceIp() }.getOrDefault("")
        val epoch = ++generation
        val checking = replacePending { release ->
            dialogHost.showBusy(
                title = "收到哔哩哔哩账号",
                message = "正在核验来自 $source 的账号…",
                cancellable = true,
                secure = true,
                onCancel = { request.cancel() },
                onDismiss = {
                    release()
                    if (epoch == generation) request.cancel()
                    account.close()
                },
            )
        }
        request.run(
            work = { req -> req.verifyLanBiliAccount(account) },
            failed = { error ->
                if (epoch != generation) return@run
                checking.dismiss()
                dialogHost.notify(
                    if (error is LiveException.Expired) "账号凭据已失效或已处理"
                    else "无法核验收到的哔哩哔哩账号"
                )
            },
            discard = { it.close() },
            release = { account.close() },
        ) { login ->
            if (epoch != generation || host.isFinishing || host.isDestroyed) {
                login.close()
                return@run
            }
            val name = login.displayName().orEmpty().ifBlank { "哔哩哔哩用户" }
            var accepted = false
            replacePending { release ->
                dialogHost.showConfirm(
                    title = "切换哔哩哔哩账号？",
                    message = "确认切换为当前登录账号？默认仅本次会话有效，可在账号管理中加密保存。",
                    details = listOf("来源设备" to source, "账号昵称" to name),
                    positiveText = "确认切换",
                    negativeText = "取消",
                    warning = true,
                    secure = true,
                    onPositive = {
                        accepted = true
                        runCatching { login.accept() }.fold(
                            onSuccess = {
                                login.close()
                                dialogHost.notify("已切换哔哩哔哩账号")
                                onAccepted()
                            },
                            onFailure = {
                                login.close()
                                dialogHost.notify("切换账号失败，请重试")
                            },
                        )
                    },
                    onDismiss = {
                        release()
                        if (!accepted) login.close()
                    },
                )
            }.focusNegative()
        }
    }

    /** 收到任意平台的局域网账号后先核验，再由用户确认切换并自动加密保存。 */
    internal fun confirmSiteAccount(account: LanAccount, onAccepted: () -> Unit = {}) {
        if (host.isFinishing || host.isDestroyed) {
            account.close()
            return
        }
        val site = runCatching { account.site() }.getOrDefault("")
        val siteName = when (site) {
            "bilibili" -> "哔哩哔哩"
            "douyu" -> "斗鱼"
            "huya" -> "虎牙"
            "douyin" -> "抖音"
            else -> site
        }
        val source = runCatching { account.sourceIp() }.getOrDefault("")
        val epoch = ++generation
        val checking = replacePending { release ->
            dialogHost.showBusy(
                title = "收到${siteName}账号",
                message = "正在核验来自 $source 的账号…",
                cancellable = true,
                secure = true,
                onCancel = { request.cancel() },
                onDismiss = {
                    release()
                    if (epoch == generation) request.cancel()
                    account.close()
                },
            )
        }
        request.run(
            work = { req -> req.verifyLanAccount(account) },
            failed = { error ->
                if (epoch != generation) return@run
                checking.dismiss()
                dialogHost.notify(
                    if (error is LiveException.Expired) "账号凭据已失效或已处理"
                    else "无法核验收到的${siteName}账号"
                )
            },
            discard = { it.close() },
            release = { account.close() },
        ) { pendingAccount ->
            if (epoch != generation || host.isFinishing || host.isDestroyed) {
                pendingAccount.close()
                return@run
            }
            val name = pendingAccount.displayName().ifBlank { "${siteName}用户" }
            var accepted = false
            replacePending { release ->
                dialogHost.showConfirm(
                    title = "切换${siteName}账号？",
                    message = "确认切换为当前登录账号并自动加密保存到本机？",
                    details = listOf("来源设备" to source, "平台" to siteName, "账号昵称" to name),
                    positiveText = "确认切换",
                    negativeText = "取消",
                    warning = true,
                    secure = true,
                    onPositive = {
                        accepted = true
                        request.run(
                            work = { AccountStore.acceptLanAccount(host, pendingAccount) },
                            failed = {
                                pendingAccount.close()
                                dialogHost.notify("切换或保存账号失败，请重试")
                            },
                            release = { pendingAccount.close() },
                        ) {
                            dialogHost.notify("已切换并保存${siteName}账号")
                            onAccepted()
                        }
                    },
                    onDismiss = {
                        release()
                        if (!accepted) pendingAccount.close()
                    },
                )
            }.focusNegative()
        }
    }

    /** 收到局域网推送的 WebDAV 配置后，经 1 次确认直接加密保存到本机。 */
    internal fun confirmWebDavConfig(config: LanWebDavConfig) {
        if (host.isFinishing || host.isDestroyed) {
            config.close()
            return
        }
        val source = runCatching { config.sourceIp() }.getOrDefault("")
        val url = runCatching { config.url() }.getOrDefault("")
        val user = runCatching { config.username() }.getOrDefault("")
        val plain = runCatching { config.isPlainHttp() }.getOrDefault(false)
        val message = buildString {
            if (plain) appendLine("提示：内网 HTTP 明文传输，仅建议在可信局域网内使用。")
            append("确认保存并加密存储在当前设备？")
        }
        var accepted = false
        replacePending { release ->
            dialogHost.showConfirm(
                title = "接收 WebDAV 配置？",
                message = message,
                details = listOf(
                    "来源设备" to source,
                    "地址" to url,
                    "用户名" to user.ifBlank { "匿名" },
                ),
                positiveText = "确认并保存",
                negativeText = "取消",
                warning = plain,
                secure = true,
                onPositive = {
                    accepted = true
                    val secret = runCatching { config.takePassword() }.getOrNull()
                    try {
                        if (secret == null) {
                            dialogHost.notify("配置凭据已失效")
                        } else if (WebDavStore.save(host, url, user, secret)) {
                            onWebDavUpdated()
                            dialogHost.notify("已接收并加密保存 WebDAV 配置")
                        } else {
                            dialogHost.notify("保存 WebDAV 配置失败")
                        }
                    } finally {
                        secret?.fill(0)
                        config.close()
                    }
                },
                onDismiss = {
                    release()
                    if (!accepted) config.close()
                },
            )
        }.focusNegative()
    }

    fun stop() {
        generation++
        document?.cancel()
        document = null
        request.cancel()
        reading = false
        closeReview()
        pending?.dismiss()
        pending = null
    }
}
