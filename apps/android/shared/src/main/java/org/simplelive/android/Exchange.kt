package org.simplelive.android

import org.simplelive.bridge.AccountStore
import org.simplelive.bridge.RequestSlot
import org.simplelive.bridge.Library

import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.net.Uri
import android.os.CancellationSignal
import android.os.Handler
import android.os.Looper
import android.view.WindowManager
import android.widget.EditText
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.ImportSummary
import uniffi.simple_live_ffi.LanAccount
import uniffi.simple_live_ffi.LanBiliAccount
import uniffi.simple_live_ffi.LanPeer
import uniffi.simple_live_ffi.LanReceiver
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.ZipImport
import java.io.InputStream

internal class Exchange(
    private val host: ComponentActivity,
    private val library: Library,
    private val onChanged: (Kind?) -> Unit = {},
    private val showCode: ((String) -> Unit)? = null,
) {
    private var receiver: LanReceiver? = null
    private var receiving: AlertDialog? = null
    private val request = RequestSlot()
    private val handler = Handler(Looper.getMainLooper())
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

    fun menu() = menu(null)

    fun menu(parent: (() -> Unit)?) {
        stop()
        val menu = pick("同步与导入", listOf("开启局域网接收与发现", "手动输入地址发送", "从 JSON 文件导入", "从 ZIP 备份导入", "撤销上次列表更改")) {
            when (it) {
                0 -> receive()
                1 -> select(::manual)
                2 -> importJson()
                3 -> importZip()
                4 -> confirmUndo()
            }
        }
        menu.restoreParentOnCancel(parent) {
            if (pending !== menu) false else {
                stop()
                true
            }
        }
    }

    fun localMenu(parent: (() -> Unit)?, openSync: (() -> Unit)? = null) {
        stop()
        val labels = buildList {
            if (openSync != null) add("打开「同步」页面")
            add("从 JSON 文件导入")
            add("从 ZIP 备份导入")
            add("撤销上次列表更改")
        }
        val menu = pick("局域网同步与导入", labels) { index ->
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
            val options = choices.map { lists.getValue(it) }.toTypedArray()
            var selected = false
            val dialog = AlertDialog.Builder(host).setTitle("选择一份列表 · 跳过账号和设置")
                .setNegativeButton("取消", null)
                .setItems(options) { _, index ->
                    selected = true
                    library.run({ db -> archive.use { it.preview(db, choices[index]) } }, {
                        archive.close()
                        if (token == generation) host.notice("所选列表格式无效，未写入")
                    }, { it.plan.close() }) {
                        if (token == generation) preview(it, fromZip = true) else it.plan.close()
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

    /** 扫码只填入已确认的地址，后续仍核对设备并单独确认要发送的列表。 */
    fun sendListTo(address: String) {
        stop()
        select { kind -> connect(kind, address) }
    }

    private fun manual(kind: Kind) {
        val input = EditText(host).apply { hint = "局域网 IPv4 地址"; isSingleLine = true }
        show(AlertDialog.Builder(host).setTitle("连接接收设备").setView(input)
            .setNegativeButton("取消", null).setPositiveButton("连接") { _, _ ->
                connect(kind, input.text.toString().trim())
            })
    }

    private fun devices(session: LanReceiver, kind: Kind) {
        val peers = session.devices()
        var chosen: LanPeer? = null
        val dialog = AlertDialog.Builder(host).setTitle("选择接收设备")
            .setNegativeButton("返回", null)
            .setNeutralButton("刷新发现") { _, _ ->
                session.refresh()
                host.notice("正在重新发现，请稍后再选设备")
            }
            .setPositiveButton("输入地址") { _, _ -> manual(kind) }
        if (peers.isEmpty()) {
            dialog.setMessage("暂未发现设备。请让对方开启接收，确认在同一局域网，或直接输入地址。")
        } else {
            dialog.setItems(peers.map { it.label() }.toTypedArray()) { _, index ->
                chosen = peers[index]
                connect(kind, discovered = chosen)
            }
        }
        show(dialog) { peers.filterNot { it === chosen }.forEach { it.close() } }
    }

    private fun progress(message: String) = show(AlertDialog.Builder(host).setMessage(message)
        .setOnCancelListener { request.cancel() }
        .setNegativeButton("取消") { _, _ -> request.cancel() })

    private fun connect(kind: Kind, address: String = "", discovered: LanPeer? = null) {
        val connecting = progress("正在核对接收设备…")
        request.run(
            { if (discovered == null) it.peer(address) else it.verifyPeer(discovered) },
            {
                connecting.dismiss()
                host.notice(if (it is LiveException.Expired) "设备已变化，请刷新后重选" else "连接失败，请核对地址和接收状态")
            },
            { it.close() },
            { discovered?.close() }
        ) { peer ->
            if (connecting.isShowing) confirmSend(kind, peer) else peer.close()
        }
    }

    private fun confirmSend(kind: Kind, peer: LanPeer) {
        var accepted = false
        val epoch = generation
        val dialog = AlertDialog.Builder(host).setTitle("发送${lists[kind]}？")
            .setMessage("${peer.label()}\n\n将以明文发送此列表，请在可信网络中核对地址。旧版可能直接合并数据。")
            .setNegativeButton("取消", null)
            .setPositiveButton("发送") { _, _ ->
                accepted = true
                val sending = progress("正在发送${lists[kind]}…")
                library.run({ it }, {
                    sending.dismiss()
                    peer.close()
                    host.notice(it.publicMessage())
                }, { peer.close() }) { db ->
                    if (generation != epoch || !sending.isShowing) return@run peer.close()
                    request.run({ it.sendList(peer, db, kind) }, {
                        sending.dismiss()
                        host.notice(when (it) {
                            is LiveException.Expired -> "设备已变化，未发送"
                            is LiveException.Unsupported -> "旧版电视端不支持单独接收分组"
                            is LiveException.InvalidInput -> "列表为空或格式不兼容，未发送"
                            else -> "发送未完成，请检查两端状态"
                        })
                    }, release = { peer.close() }) {
                        sending.dismiss()
                        host.notice("对方已接收，请在接收端核对结果")
                    }
                }
            }
        show(dialog) { if (!accepted) peer.close() }.getButton(AlertDialog.BUTTON_NEGATIVE).requestFocus()
    }

    fun receive() {
        if (host.isFinishing || host.isDestroyed || receiving != null) return
        val epoch = ++generation
        val dialog = AlertDialog.Builder(host).setTitle("局域网接收与发现")
            .setMessage("正在开启，请只在可信网络使用")
            .apply {
                showCode?.let { display ->
                    setView(android.widget.Button(host).apply {
                        text = "显示本机二维码"
                        setOnClickListener {
                            val status = receiver?.status()
                            if (status?.receiving == true && status.addresses.isNotEmpty()) {
                                display(status.addresses.joinToString(";"))
                            } else host.notice("暂时没有可用的接收地址")
                        }
                    })
                }
            }
            .setNegativeButton("停止", null)
            .setNeutralButton("选择设备发送", null)
            .setPositiveButton("预览下一份", null)
            .setOnDismissListener { if (epoch == generation) stop() }.show()
        receiving = dialog
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).isEnabled = false
        dialog.getButton(AlertDialog.BUTTON_NEUTRAL).isEnabled = false
        request.run({
            if (epoch != generation) throw LiveException.Cancelled()
            val listener = LanReceiver()
            if (epoch != generation) {
                listener.close()
                throw LiveException.Cancelled()
            }
            listener
        }, {
            if (epoch == generation) {
                stop()
                host.notice("无法开启收发，请检查网络和端口")
            }
        }, { it.close() }) {
            if (epoch != generation) return@run it.close()
            val session = it
            receiver = session
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener { next(session) }
            dialog.getButton(AlertDialog.BUTTON_NEUTRAL).apply {
                isEnabled = true
                setOnClickListener { select { kind -> devices(session, kind) } }
            }
            poll()
        }
    }

    private fun poll() {
        val session = receiver ?: return
        val dialog = receiving ?: return
        val status = session.status()
        val ip = status.addresses.joinToString("　").ifBlank { "未找到局域网 IPv4 地址" }
        val receivingText = if (status.receiving) "本机　$ip" else "接收端口不可用，只能发送"
        val devicesText = if (status.discovering) "已发现 ${status.devices} 台设备" else "自动发现不可用，请手动输入地址"
        dialog.setMessage("$receivingText\n$devicesText　待预览 ${status.pending} 份\n\n" +
            "请在可信局域网内使用。明文传输，逐份确认后写入。\n停止或进入后台会关闭监听，丢弃待确认数据。")
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).isEnabled = !reading && status.pending > 0
        dialog.getButton(AlertDialog.BUTTON_NEUTRAL).isEnabled = !reading
        handler.postDelayed(::poll, 1000)
    }

    private fun next(session: LanReceiver) {
        if (reading || session !== receiver) return
        reading = true
        receiving?.getButton(AlertDialog.BUTTON_POSITIVE)?.isEnabled = false
        receiving?.getButton(AlertDialog.BUTTON_NEUTRAL)?.isEnabled = false
        library.run({ session.receive(it) }, {
            if (receiver === session) {
                reading = false
                host.notice("本份数据无法预览，已跳过。请检查来源格式后重发。")
            }
        }, { it?.plan?.close() }) { summary ->
            if (session !== receiver) summary?.plan?.close()
            else {
                reading = false
                if (summary != null) preview(summary)
            }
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

    fun stop() {
        generation++
        // 文件选择器也会触发 onStop。保留等待返回的列表类型，只取消已经开始的读取。
        document?.cancel()
        document = null
        handler.removeCallbacksAndMessages(null)
        request.cancel()
        receiver?.stop()
        receiver?.close()
        receiver = null
        reading = false
        receiving?.dismiss()
        receiving = null
        review.close()
        pending?.dismiss()
        pending = null
    }
}
