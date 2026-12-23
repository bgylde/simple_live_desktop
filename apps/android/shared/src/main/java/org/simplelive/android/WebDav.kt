package org.simplelive.android

import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Build
import android.text.InputFilter
import android.text.InputType
import android.text.method.PasswordTransformationMethod
import android.view.KeyEvent
import android.view.View
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.RadioButton
import android.widget.RadioGroup
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import org.simplelive.bridge.Library
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.DavPlan
import uniffi.simple_live_ffi.DavReview
import uniffi.simple_live_ffi.ImportPlan
import uniffi.simple_live_ffi.ImportSummary
import uniffi.simple_live_ffi.ListBackup
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.ReplacementPlan
import uniffi.simple_live_ffi.SiteRequest
import java.nio.CharBuffer

/** 网络始终走同一份 Rust 预览计划。UI 测试可以在此边界替换传输。 */
internal interface DavTransport {
    fun read(request: SiteRequest, db: LiveLibrary, address: String, user: String, secret: ByteArray, list: Kind): DavReview
    fun upload(request: SiteRequest, plan: DavPlan)
}

private object NativeDav : DavTransport {
    override fun read(request: SiteRequest, db: LiveLibrary, address: String, user: String, secret: ByteArray, list: Kind) =
        request.davPreview(db, address, user, secret, list)
    override fun upload(request: SiteRequest, plan: DavPlan) = request.davUpload(plan)
}

// 部分老款盒子使用普通 UI 模式且没有 Leanback，仅声明电视硬件。
@Suppress("DEPRECATION")
internal fun webDavUsesRemote(uiMode: Int, hasFeature: (String) -> Boolean): Boolean =
    uiMode and Configuration.UI_MODE_TYPE_MASK == Configuration.UI_MODE_TYPE_TELEVISION ||
        hasFeature(PackageManager.FEATURE_LEANBACK) || hasFeature(PackageManager.FEATURE_TELEVISION)

/** 在 Activity.onCreate 创建，onStop 撤销网络请求和未确认的所有操作。 */
internal class WebDav(
    private val host: ComponentActivity,
    private val library: Library,
    private val transport: DavTransport = NativeDav,
    private val onUploaded: () -> Unit = {},
    private val onChanged: (Kind?) -> Unit = {},
) {
    private val television = webDavUsesRemote(host.resources.configuration.uiMode, host.packageManager::hasSystemFeature)
    private val request = RequestSlot()
    private val lists = linkedMapOf(Kind.FAVORITES to "关注", Kind.HISTORY to "历史",
        Kind.KEYWORDS to "屏蔽词", Kind.TAGS to "分组")
    private var dialog: AlertDialog? = null
    private val reviewRows = ImportRows()
    internal val visibleDialog get() = reviewRows.dialog ?: dialog
    private var remote: DavPlan? = null
    private var incoming: ImportPlan? = null
    private var replacement: ReplacementPlan? = null
    private var pendingSecret: ByteArray? = null
    @Volatile private var generation = 0

    // 系统文件选择器会让 Activity 暂停。此时只留已经重编码的白名单 ZIP 句柄。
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

    private fun show(builder: AlertDialog.Builder, initialFocus: View? = null, release: () -> Unit = {}): AlertDialog {
        reviewRows.close()
        val previous = dialog
        val next = builder.create()
        dialog = next
        previous?.dismiss()
        next.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        if (television && initialFocus != null) {
            next.window?.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_HIDDEN or
                WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
        }
        next.setOnCancelListener { if (dialog === next) stop() }
        next.setOnDismissListener {
            release()
            if (dialog === next) stop()
        }
        next.show()
        // 电视上连续按确认不应直接提交刚刚弹出的写入操作。
        when {
            initialFocus != null -> initialFocus.requestFocus()
            next.listView != null -> next.listView.requestFocus()
            else -> next.getButton(AlertDialog.BUTTON_NEGATIVE)?.requestFocus()
        }
        return next
    }

    private fun busy(message: String, cancellable: Boolean = true) {
        val builder = AlertDialog.Builder(host).setMessage(message).setCancelable(cancellable)
        if (cancellable) builder.setNegativeButton("取消") { _, _ -> stop() }
        show(builder)
    }

    private fun finish(message: String) {
        stop()
        Toast.makeText(host, message, Toast.LENGTH_LONG).show()
    }

    private fun failed(error: Throwable) = finish(when (error) {
        is LiveException.InvalidInput -> "请检查 HTTPS 地址与账号。地址不要带账号、查询参数或片段。"
        is LiveException.Forbidden -> "服务拒绝访问或要求重定向，请核对最终地址与凭据"
        is LiveException.Expired -> "远端已变化或预览已失效，请重新预览"
        is LiveException.Malformed -> "文件格式不兼容或过大。列表上限 8 MiB，备份上限 32 MiB。"
        is LiveException.Storage -> "本机数据已变化或暂不可用，请重新预览"
        else -> "操作未完成，请检查连接并重新预览"
    })

    fun menu() = menu(null)

    fun connect() {
        if (host.isFinishing || host.isDestroyed) return
        stop()
        form()
    }

    fun exportZip() {
        if (host.isFinishing || host.isDestroyed) return
        stop()
        save { it.listBackup() }
    }

    fun menu(parent: (() -> Unit)?) {
        if (host.isFinishing || host.isDestroyed) return
        stop()
        val menu = show(AlertDialog.Builder(host).setTitle("WebDAV 与备份")
            .setItems(arrayOf("预览 WebDAV", "导出本机列表 ZIP", "撤销上次本机列表更改")) { _, index ->
                when (index) {
                    0 -> form()
                    1 -> save { it.listBackup() }
                    2 -> show(AlertDialog.Builder(host).setTitle("撤销上次本机列表更改？")
                        .setMessage("仅恢复最近一次导入或普通屏蔽词保存，远端文件不受影响。")
                        .setNegativeButton("取消", null).setPositiveButton("撤销") { _, _ ->
                            busy("正在撤销…", cancellable = false)
                            val token = generation
                            library.run({ it.undo() }, { if (token == generation) failed(it) }) {
                                if (it > 0) onChanged(null)
                                if (token == generation) finish(if (it > 0) "已还原 $it 项" else "没有可还原的记录")
                            }
                        })
                }
            }.setNegativeButton("返回", null))
        menu.restoreParentOnCancel(parent) {
            if (dialog !== menu) false else {
                stop()
                true
            }
        }
    }

    private fun form() {
        val panel = LinearLayout(host).apply {
            orientation = LinearLayout.VERTICAL
            val margin = (20 * resources.displayMetrics.density).toInt()
            setPadding(margin, margin / 2, margin, 0)
            isSaveEnabled = false
            isSaveFromParentEnabled = false
            if (Build.VERSION.SDK_INT >= 26) importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
            if (Build.VERSION.SDK_INT >= 30) importantForContentCapture = View.IMPORTANT_FOR_CONTENT_CAPTURE_NO_EXCLUDE_DESCENDANTS
        }
        fun input(label: String, variation: Int, limit: Int) = EditText(host).apply {
            id = View.generateViewId()
            hint = label
            // 某些框架的 setSingleLine 会重置文本转换器，密码掩码须最后设置。
            isSingleLine = true
            inputType = InputType.TYPE_CLASS_TEXT or variation or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN or
                (if (variation == InputType.TYPE_TEXT_VARIATION_PASSWORD) EditorInfo.IME_ACTION_DONE else EditorInfo.IME_ACTION_NEXT)
            if (Build.VERSION.SDK_INT >= 26) imeOptions = imeOptions or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
            filters = arrayOf(InputFilter.LengthFilter(limit))
            isSaveEnabled = false
            if (television) {
                showSoftInputOnFocus = false
                setOnClickListener {
                    requestFocus()
                    host.getSystemService(InputMethodManager::class.java)?.showSoftInput(this, 0)
                }
            }
            panel.addView(this)
        }
        val url = input("HTTPS 根目录、ZIP 或 JSON 地址", InputType.TYPE_TEXT_VARIATION_URI, 4096)
        val user = input("用户名（匿名留空）", InputType.TYPE_TEXT_VARIATION_NORMAL, 1024)
        val password = input("密码（仅本次使用）", InputType.TYPE_TEXT_VARIATION_PASSWORD, 4096).apply {
            transformationMethod = PasswordTransformationMethod.getInstance()
        }
        panel.addView(TextView(host).apply { text = "单列表 JSON 类型（ZIP 忽略此项）" })
        val types = lists.keys.filter { it != Kind.TAGS }
        val selector = RadioGroup(host).apply {
            orientation = if (resources.configuration.screenWidthDp < 360 || resources.configuration.fontScale > 1.2f)
                LinearLayout.VERTICAL else LinearLayout.HORIZONTAL
            panel.addView(this)
        }
        val choices = types.map { type ->
            RadioButton(host).apply {
                id = View.generateViewId()
                text = lists.getValue(type)
                isFocusable = true
                selector.addView(this)
            }
        }
        selector.check(choices.first().id)
        panel.addView(TextView(host).apply {
            text = "根目录默认读取 simple_live_app/backup.zip。账号和密码均留空表示匿名访问。预览不会写入。"
        })
        val form = show(AlertDialog.Builder(host).setTitle("连接 WebDAV")
            .setView(ScrollView(host).apply { addView(panel) })
            .setNegativeButton("取消", null)
            .setPositiveButton("读取预览", null), initialFocus = url) {
            password.text.clear()
            user.text.clear()
            url.text.clear()
        }
        val read = form.getButton(AlertDialog.BUTTON_POSITIVE)
        val cancel = form.getButton(AlertDialog.BUTTON_NEGATIVE)
        fun vertical(top: View, bottom: View) {
            top.nextFocusDownId = bottom.id
            bottom.nextFocusUpId = top.id
        }
        vertical(url, user)
        vertical(user, password)
        if (selector.orientation == LinearLayout.HORIZONTAL) {
            fun focusChoice(id: Int) {
                password.nextFocusDownId = id
                read.nextFocusUpId = id
                cancel.nextFocusUpId = id
            }
            focusChoice(selector.checkedRadioButtonId)
            selector.setOnCheckedChangeListener { _, id -> focusChoice(id) }
            choices.forEach {
                it.nextFocusUpId = password.id
                it.nextFocusDownId = read.id
            }
        } else {
            vertical(password, choices.first())
            choices.zipWithNext(::vertical)
            vertical(choices.last(), read)
            cancel.nextFocusUpId = choices.last().id
        }
        if (television) remoteNavigation(form)
        read.setOnClickListener {
            if (dialog !== form || !form.isShowing) return@setOnClickListener
            val address = url.text.toString().trim()
            val authority = address.substringAfter("://", "").substringBefore('/')
            fun reject(field: EditText, message: String) {
                field.requestFocus()
                field.error = message
            }
            // 就地反馈明显错误，不把空输入或含凭据的地址交给网络层。最终解析由 Rust 统一处理。
            if (!address.startsWith("https://", ignoreCase = true) || authority.isBlank() ||
                '@' in authority || address.any { it.isWhitespace() || it.isISOControl() || it in "?#\\" } ||
                address.toByteArray().size > 4096) {
                return@setOnClickListener reject(url, "请输入 HTTPS 地址，不要带账号、查询参数或片段")
            }
            val name = user.text.toString()
            if (name.isEmpty() && password.text.isNotEmpty() || name.any { it == ':' || it.isISOControl() } ||
                name.toByteArray().size > 1024) {
                return@setOnClickListener reject(user, "请核对用户名。匿名访问时用户名和密码都应留空")
            }
            if (name.isNotEmpty() && password.text.isEmpty() || password.text.any { it.isISOControl() }) {
                return@setOnClickListener reject(password, "请核对密码。匿名访问时请同时清空用户名")
            }
            val encoded = Charsets.UTF_8.encode(CharBuffer.wrap(password.text))
            val secret = try {
                if (encoded.remaining() > 4096) return@setOnClickListener reject(password, "密码过长")
                ByteArray(encoded.remaining()).also { encoded.get(it) }
            } finally {
                if (encoded.hasArray()) encoded.array().fill(0)
            }
            val type = types[choices.indexOfFirst { it.isChecked }]
            password.text.clear()
            user.text.clear()
            url.text.clear()
            preview(address, name, secret, type)
        }
    }

    private fun remoteNavigation(form: AlertDialog) {
        form.setOnKeyListener { _, key, event ->
            val current = form.currentFocus ?: return@setOnKeyListener false
            if (ViewCompat.getRootWindowInsets(current)?.isVisible(WindowInsetsCompat.Type.ime()) == true)
                return@setOnKeyListener false
            when (key) {
                KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN -> {
                    // EditText 和 ScrollView 可能先于系统焦点搜索消费方向键。
                    if (event.action == KeyEvent.ACTION_DOWN) {
                        val target = if (key == KeyEvent.KEYCODE_DPAD_UP) current.nextFocusUpId else current.nextFocusDownId
                        if (target != View.NO_ID) form.findViewById<View>(target)?.requestFocus()
                    }
                    true
                }
                KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> {
                    if (current !is EditText) return@setOnKeyListener false
                    if (event.action == KeyEvent.ACTION_UP && !event.isCanceled) current.performClick()
                    true
                }
                else -> false
            }
        }
    }

    private fun preview(address: String, user: String, secret: ByteArray, list: Kind) {
        pendingSecret = secret
        busy("正在读取远端版本和本机列表…")
        val token = generation
        library.run({ it }, { if (token == generation) failed(it) }) { db ->
            if (token != generation) return@run
            pendingSecret = null
            request.run({ transport.read(it, db, address, user, secret, list) }, ::failed, { it.plan.close() },
                { secret.fill(0) }) { result ->
                if (token != generation || dialog?.isShowing != true) result.plan.close()
                else {
                    remote = result.plan
                    review(address, result)
                }
            }
        }
    }

    private fun review(address: String, result: DavReview) {
        val target = when {
            address.endsWith(".json", true) -> "单列表 JSON · $address"
            address.endsWith(".zip", true) -> "ZIP · $address"
            address.trimEnd('/').endsWith("/simple_live_app") -> "ZIP · ${address.trimEnd('/')}/backup.zip"
            else -> "ZIP · ${address.trimEnd('/')}/simple_live_app/backup.zip"
        }
        // 地址最长 4096 字节，保留完整地址供滚动核对，避免把替换风险挤到首屏之外。
        val options = AlertDialog.Builder(host).setTitle("WebDAV 预览")
            .setMessage("${result.note}\n\n$target")
            .setNegativeButton("取消", null)
        if (result.choices.isNotEmpty() || result.canSave) options.setNeutralButton("下载…") { _, _ -> downloads(result) }
        result.confirmation?.let { warning ->
            options.setPositiveButton("上传…") { _, _ ->
                show(AlertDialog.Builder(host).setTitle("确认上传预览时的本机数据？")
                    .setMessage("$warning\n上传无法在本机撤销。仅在远端版本仍匹配时写入。\n\n${result.note}\n\n$target")
                    .setNegativeButton("取消", null)
                    .setPositiveButton("确认上传") { _, _ -> upload(result.plan) })
            }
        }
        show(options)
    }

    private fun upload(plan: DavPlan) {
        if (remote !== plan) return
        remote = null
        busy("正在按预览版本上传。取消后请重新核对远端结果。")
        request.run({ transport.upload(it, plan) }, { error ->
            if (error is LiveException.Expired) {
                stop()
                show(AlertDialog.Builder(host).setTitle("需要重新预览")
                    .setMessage("远端已变化或预览已失效。本次上传已停止，请重新连接并比较最新内容。")
                    .setNegativeButton("关闭", null)
                    .setPositiveButton("重新预览") { _, _ -> form() })
            } else failed(error)
        }, release = { plan.close() }) {
            onUploaded()
            finish("服务器已确认上传")
        }
    }

    private fun downloads(result: DavReview) {
        val options = result.choices.map { "预览恢复${lists[it]}" }.toMutableList()
        if (result.canSave) options.add("另存远端列表 ZIP（排除账号和设置）")
        show(AlertDialog.Builder(host).setTitle("选择下载内容")
            .setItems(options.toTypedArray()) { _, index ->
                val selected = result.choices.getOrNull(index)
                if (selected == null) save { result.plan.download() }
                else {
                    busy("正在比较列表…")
                    val token = generation
                    library.run({ result.plan.restore(it, selected) }, { if (token == generation) failed(it) },
                        { it.plan.close() }) { summary ->
                        if (token == generation) restore(summary) else summary.plan.close()
                    }
                }
            }.setNegativeButton("取消", null))
    }

    private fun restore(summary: ImportSummary) {
        remote?.close()
        remote = null
        incoming = summary.plan
        val name = if (summary.collection == Kind.FAVORITES && summary.tagCount != null) "关注与分组"
            else lists.getValue(summary.collection)
        val preview = ImportPreview(summary)
        val builder = preview.builder(host, "恢复$name")
        if (preview.merge) builder.setPositiveButton("确认合并") { source, _ ->
            if (source !== dialog || reviewRows.dialog != null || incoming !== summary.plan) return@setPositiveButton
            incoming = null
            write(summary.collection, summary.plan) { db, plan -> db.merge(plan) }
        }
        preview.confirmation?.let { warning ->
            builder.setNeutralButton("覆盖…") { source, _ ->
                if (source !== dialog || incoming !== summary.plan) return@setNeutralButton
                val plan = runCatching { summary.plan.prepareReplacement() }.getOrElse { return@setNeutralButton failed(it) }
                replacement = plan
                incoming = null
                summary.plan.close()
                show(AlertDialog.Builder(host).setTitle("确认覆盖本机$name？")
                    .setMessage(warning)
                    .setNegativeButton("取消", null).setPositiveButton("确认覆盖") { confirmation, _ ->
                        if (confirmation !== dialog || replacement !== plan) return@setPositiveButton
                        replacement = null
                        write(summary.collection, plan) { db, ready -> db.replace(ready) }
                    })
            }
        }
        reviewRows.bind(show(builder), preview)
    }

    // 预览和确认共用已打开的库。确认后仅存储队列持有计划，stop() 只撤销界面回调。
    private fun <T : AutoCloseable> write(collection: Kind, plan: T, work: (LiveLibrary, T) -> Int) {
        val token = generation
        try {
            busy("正在写入本机列表…", cancellable = false)
            library.run({ db -> plan.use { work(db, it) } }, { if (token == generation) failed(it) }) {
                if (it > 0) onChanged(collection)
                if (token == generation) finish("已更新 $it 项")
            }
        } catch (error: RuntimeException) {
            // 窗口已失效或任务未能入队。
            plan.close()
            if (token == generation) failed(error)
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
        pendingSecret?.fill(0)
        pendingSecret = null
        remote?.close()
        remote = null
        incoming?.close()
        incoming = null
        replacement?.close()
        replacement = null
        reviewRows.close()
        val current = dialog
        dialog = null
        current?.dismiss()
    }
}
