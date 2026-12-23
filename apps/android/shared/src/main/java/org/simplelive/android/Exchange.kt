package org.simplelive.android

import org.simplelive.bridge.AccountStore
import org.simplelive.bridge.RequestSlot
import org.simplelive.bridge.Library
import org.simplelive.bridge.WebDavStore

import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.net.Uri
import android.os.CancellationSignal
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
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
) {
    private val request = RequestSlot()
    private val lists = linkedMapOf(Kind.FAVORITES to "关注", Kind.HISTORY to "历史",
        Kind.KEYWORDS to "屏蔽词", Kind.TAGS to "分组")
    private var importing: Kind? = null
    private var document: JsonDocument? = null
    @Volatile private var generation = 0
    private var pending: AlertDialog? = null
    private val review = ImportRows()
    internal val visibleDialog get() = (review.dialog ?: pending)?.takeIf { it.isShowing }
    private var reading = false
    private val zipPicker = host.registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            if (uri.scheme == "content") openZip(uri)
            else host.notice("请从系统文件选择器选择 ZIP 备份")
        }
    }
    private val picker = host.registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        val kind = importing ?: return@registerForActivityResult
        importing = null
        if (uri == null) return@registerForActivityResult
        if (uri.scheme != "content") {
            host.notice("请从系统文件选择器选择 JSON 文件")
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

    internal fun openJson(kind: Kind, open: (CancellationSignal) -> InputStream) {
        if (host.isFinishing || host.isDestroyed) return
        val token = ++generation
        val signal = CancellationSignal()
        val job = JsonDocument(signal::cancel)
        document?.cancel()
        document = job
        val loading = show(AlertDialog.Builder(host).setMessage("正在检查 JSON 列表…")
            .setNegativeButton("取消", null)) {
            if (document === job) {
                document = null
                job.cancel()
                if (token == generation) request.cancel()
            }
        }
        fun current() = document === job && token == generation && pending === loading &&
            loading.isShowing && !host.isFinishing && !host.isDestroyed
        fun failed(error: Throwable) {
            if (!current()) return
            document = null
            loading.dismiss()
            host.notice(if (error is JsonDocument.TooLarge) "JSON 列表超过 8 MiB" else "无法读取列表，请检查 JSON 格式和大小")
        }

        // 与 ZIP 相同，文件读取用工作线程，数据库队列只生成预览，不等待文件提供器。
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
        val menu = pick("同步与导入", labels) { index ->
            val adjusted = if (openSync != null) index else index + 1
            when (adjusted) {
                0 -> openSync?.invoke()
                1 -> importJson()
                2 -> importZip()
                3 -> confirmUndo()
            }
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
            host.notice("本机没有文件选择器，请使用局域网接收")
        }
    }

    fun importZip() {
        try {
            zipPicker.launch(arrayOf("application/zip", "application/x-zip-compressed", "application/octet-stream"))
        } catch (_: ActivityNotFoundException) {
            host.notice("本机没有文件选择器，请使用局域网接收")
        }
    }

    fun confirmUndo() {
        show(AlertDialog.Builder(host).setTitle("撤销最近一次列表更改？")
            .setMessage("只撤销最近一次导入或屏蔽词保存。之后单独编辑过的记录会保留。")
            .setNegativeButton("取消", null).setPositiveButton("撤销") { _, _ ->
                library.run({ db -> db.undo() }) { n ->
                    if (n > 0) onChanged(null)
                    host.notice(if (n == 0) "没有可恢复的记录" else "已还原 $n 项")
                }
            }).getButton(AlertDialog.BUTTON_NEGATIVE).requestFocus()
    }

    private fun openZip(uri: Uri) {
        val token = ++generation
        val loading = show(AlertDialog.Builder(host).setMessage("正在检查 ZIP 备份…")
            .setOnCancelListener { stop() }.setNegativeButton("取消") { _, _ -> stop() })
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
            host.notice(if (it is LiveException.InvalidInput) "ZIP 备份超过 32 MiB" else "无法读取 ZIP，请检查备份格式和大小")
        }, { it.first.close() }) { (archive, choices) ->
            if (token != generation || !loading.isShowing) return@run archive.close()
            val options = (listOf("一键合并全部（推荐，可一次撤销）") + choices.map { "仅预览${lists.getValue(it)}" }).toTypedArray()
            var selected = false
            val dialog = AlertDialog.Builder(host).setTitle("ZIP 备份 · 跳过账号和设置")
                .setNegativeButton("取消", null)
                .setItems(options) { _, index ->
                    selected = true
                    if (index == 0) {
                        library.run({ db -> archive.use { it.applyAll(db, false) } }, {
                            archive.close()
                            if (token == generation) host.notice("ZIP 合并失败，未写入")
                        }) { report ->
                            if (token == generation) {
                                if (report.localChanged) onChanged(null)
                                host.notice(report.summary)
                            }
                        }
                    } else {
                        val choice = choices[index - 1]
                        library.run({ db -> archive.use { it.preview(db, choice) } }, {
                            archive.close()
                            if (token == generation) host.notice("所选列表格式无效，未写入")
                        }, { it.plan.close() }) {
                            if (token == generation) preview(it, fromZip = true) else it.plan.close()
                        }
                    }
                }
            show(dialog) { if (!selected) archive.close() }
        }
    }

    private fun show(builder: AlertDialog.Builder, release: () -> Unit = {}): AlertDialog {
        review.close()
        pending?.dismiss()
        val dialog = builder.setOnDismissListener {
            if (pending === it) pending = null
            release()
        }.show()
        pending = dialog
        return dialog
    }

    private fun pick(title: String, items: List<String>, choose: (Int) -> Unit): AlertDialog {
        return show(AlertDialog.Builder(host).setTitle(title)
            .setItems(items.toTypedArray()) { _, index -> choose(index) }
            .setNegativeButton("返回", null))
    }

    private fun select(action: (Kind) -> Unit) {
        pick("选择列表", lists.values.toList()) { action(lists.keys.elementAt(it)) }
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
        val dialog = preview.builder(host, "$title · 导入预览", prefix)
        if (preview.merge) dialog.setPositiveButton("确认合并") { source, _ ->
            if (source !== pending || review.dialog != null || applying) return@setPositiveButton
            applying = true
            write(summary.collection) { db -> summary.plan.use { db.merge(it) } }
        }
        preview.confirmation?.let { warning ->
            dialog.setNeutralButton("整表覆盖…") { source, _ ->
                if (source === pending && !applying) confirmReplace(summary, title, warning)
            }
        }
        val window = show(dialog) { if (!applying) summary.plan.close() }
        review.bind(window, preview)
        window.getButton(AlertDialog.BUTTON_NEGATIVE).requestFocus()
    }

    private fun confirmReplace(summary: ImportSummary, title: String, warning: String) {
        val plan = runCatching { summary.plan.prepareReplacement() }.getOrElse {
            return host.notice("无法覆盖，请重新预览")
        }
        var accepted = false
        val dialog = AlertDialog.Builder(host).setTitle("确认覆盖$title？")
            .setMessage(warning)
            .setNegativeButton("取消", null)
            .setPositiveButton("确认覆盖") { source, _ ->
                if (source !== pending || accepted) return@setPositiveButton
                accepted = true
                write(summary.collection) { db -> plan.use { db.replace(it) } }
            }
        show(dialog) { if (!accepted) plan.close() }.getButton(AlertDialog.BUTTON_NEGATIVE).requestFocus()
    }

    private fun write(collection: Kind, apply: (LiveLibrary) -> Int) {
        library.run(apply, { host.notice("写入失败或本机数据已改变，请重新预览") }) {
            if (it > 0) onChanged(collection)
            host.notice(if (it == 0) "没有需要更改的记录" else "已更新 $it 项")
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
        val checking = show(
            AlertDialog.Builder(host).setTitle("收到哔哩哔哩账号")
                .setMessage("正在核验来自 $source 的账号…")
                .setNegativeButton("取消") { _, _ -> request.cancel() }
        ) {
            if (epoch == generation) request.cancel()
            account.close()
        }
        checking.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        request.run(
            work = { req -> req.verifyLanBiliAccount(account) },
            failed = { error ->
                if (epoch != generation) return@run
                checking.dismiss()
                host.notice(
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
            val dialog = show(
                AlertDialog.Builder(host).setTitle("切换哔哩哔哩账号？")
                    .setMessage("收到来自 $source 的哔哩哔哩账号：$name\n\n确认切换为当前登录账号？默认仅本次会话有效，可在账号管理中加密保存。")
                    .setNegativeButton("取消", null)
                    .setPositiveButton("确认切换") { _, _ ->
                        accepted = true
                        runCatching { login.accept() }.fold(
                            onSuccess = {
                                login.close()
                                host.notice("已切换哔哩哔哩账号")
                                onAccepted()
                            },
                            onFailure = {
                                login.close()
                                host.notice("切换账号失败，请重试")
                            },
                        )
                    }
            ) {
                if (!accepted) login.close()
            }
            dialog.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
            dialog.getButton(AlertDialog.BUTTON_NEGATIVE)?.requestFocus()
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
        val checking = show(
            AlertDialog.Builder(host).setTitle("收到${siteName}账号")
                .setMessage("正在核验来自 $source 的账号…")
                .setNegativeButton("取消") { _, _ -> request.cancel() }
        ) {
            if (epoch == generation) request.cancel()
            account.close()
        }
        checking.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        request.run(
            work = { req -> req.verifyLanAccount(account) },
            failed = { error ->
                if (epoch != generation) return@run
                checking.dismiss()
                host.notice(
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
            val dialog = show(
                AlertDialog.Builder(host).setTitle("切换${siteName}账号？")
                    .setMessage("收到来自 $source 的${siteName}账号：$name\n\n确认切换为当前登录账号并自动加密保存到本机？")
                    .setNegativeButton("取消", null)
                    .setPositiveButton("确认切换") { _, _ ->
                        accepted = true
                        request.run(
                            work = { AccountStore.acceptLanAccount(host, pendingAccount) },
                            failed = {
                                pendingAccount.close()
                                host.notice("切换或保存账号失败，请重试")
                            },
                            release = { pendingAccount.close() },
                        ) {
                            host.notice("已切换并保存${siteName}账号")
                            onAccepted()
                        }
                    }
            ) {
                if (!accepted) pendingAccount.close()
            }
            dialog.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
            dialog.getButton(AlertDialog.BUTTON_NEGATIVE)?.requestFocus()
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
        val note = buildString {
            appendLine("来自 $source 的 WebDAV 配置：")
            appendLine("地址：$url")
            appendLine("用户名：${user.ifBlank { "匿名" }}")
            if (plain) appendLine("提示：内网 HTTP 明文传输，仅建议在可信局域网内使用。")
            append("确认保存并加密存储在当前设备？")
        }
        var accepted = false
        val dialog = show(
            AlertDialog.Builder(host)
                .setTitle("接收 WebDAV 配置？")
                .setMessage(note)
                .setNegativeButton("取消", null)
                .setPositiveButton("确认并保存") { _, _ ->
                    accepted = true
                    val secret = runCatching { config.takePassword() }.getOrNull()
                    try {
                        if (secret == null) {
                            host.notice("配置凭据已失效")
                        } else if (WebDavStore.save(host, url, user, secret)) {
                            onWebDavUpdated()
                            host.notice("已接收并加密保存 WebDAV 配置")
                        } else {
                            host.notice("保存 WebDAV 配置失败")
                        }
                    } finally {
                        secret?.fill(0)
                        config.close()
                    }
                }
        ) {
            if (!accepted) config.close()
        }
        dialog.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        dialog.getButton(AlertDialog.BUTTON_NEGATIVE)?.requestFocus()
    }

    fun stop() {
        generation++
        document?.cancel()
        document = null
        request.cancel()
        reading = false
        review.close()
        pending?.dismiss()
        pending = null
    }
}
