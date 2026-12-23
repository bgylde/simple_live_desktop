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
    private val onChanged: (Kind?) -> Unit = {},
) {
    private val television = webDavUsesRemote(host.resources.configuration.uiMode, host.packageManager::hasSystemFeature)
    private val request = RequestSlot()
    private var dialog: AlertDialog? = null
    internal val visibleDialog get() = dialog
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

    private fun show(builder: AlertDialog.Builder, initialFocus: View? = null, release: () -> Unit = {}): AlertDialog {
        val previous = dialog
        val next = builder.create()
        dialog = next
        previous?.dismiss()
        next.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        if (television && initialFocus != null) {
            next.window?.setSoftInputMode(
                WindowManager.LayoutParams.SOFT_INPUT_STATE_HIDDEN or
                    WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE
            )
        }
        next.setOnCancelListener { if (dialog === next) stop() }
        next.setOnDismissListener {
            release()
            if (dialog === next) stop()
        }
        next.show()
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
                        show(
                            AlertDialog.Builder(host)
                                .setTitle("旧版备份含额外文件")
                                .setMessage(result.note)
                                .setNegativeButton("取消", null)
                                .setNeutralButton("另存远端原件") { _, _ -> downloadZip() }
                                .setPositiveButton("继续并升级") { _, _ ->
                                    syncNow(mode, allowLegacyExtras = true)
                                }
                        )
                    }
                }
            }
        }
    }

    fun confirmOverwrite(push: Boolean) {
        if (host.isFinishing || host.isDestroyed) return
        val cfg = WebDavStore.load(host)
        if (!cfg.configured) return form()
        show(
            AlertDialog.Builder(host)
                .setTitle(if (push) "用本机覆盖云端？" else "用云端覆盖本机？")
                .setMessage(
                    if (push) "远端备份将被替换为本机当前数据。"
                    else "本机独有记录将被移除（完成后可撤销）。"
                )
                .setNegativeButton("取消", null)
                .setPositiveButton("确认覆盖") { _, _ ->
                    syncNow(if (push) DavSyncModeFfi.PUSH_OVERWRITE else DavSyncModeFfi.PULL_OVERWRITE, true)
                }
        )
    }

    fun confirmClear() {
        if (host.isFinishing || host.isDestroyed) return
        show(
            AlertDialog.Builder(host)
                .setTitle("清除 WebDAV 配置？")
                .setMessage("仅清除本机保存的地址与加密凭据，远端备份不受影响。")
                .setNegativeButton("取消", null)
                .setPositiveButton("清除") { _, _ ->
                    WebDavStore.clear(host)
                    onUploaded()
                    finish("已清除 WebDAV 配置")
                }
        )
    }

    fun menu(parent: (() -> Unit)?) {
        if (host.isFinishing || host.isDestroyed) return
        stop()
        val cfg = WebDavStore.load(host)
        val items = if (cfg.configured) {
            arrayOf(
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
            arrayOf("配置 WebDAV", "导出本机列表 ZIP", "撤销上次同步或导入")
        }
        val menu = show(
            AlertDialog.Builder(host).setTitle("WebDAV 与备份")
                .setItems(items) { _, index ->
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
                                Toast.makeText(host, "已更新启动自动同步", Toast.LENGTH_SHORT).show()
                            }
                            5 -> {
                                WebDavStore.setAutoOptions(host, cfg.autoOnStart, !cfg.autoOnChange)
                                onUploaded()
                                Toast.makeText(host, "已更新变更自动同步", Toast.LENGTH_SHORT).show()
                            }
                            6 -> form()
                            7 -> confirmClear()
                            8 -> save { it.listBackup() }
                            9 -> confirmUndo()
                        }
                    }
                }.setNegativeButton("返回", null)
        )
        menu.restoreParentOnCancel(parent) {
            if (dialog !== menu) false else {
                stop()
                true
            }
        }
    }

    private fun confirmUndo() {
        show(
            AlertDialog.Builder(host).setTitle("撤销上次同步或导入？")
                .setMessage("恢复最近一次同步或列表导入前的本机状态。")
                .setNegativeButton("取消", null)
                .setPositiveButton("撤销") { _, _ ->
                    busy("正在撤销…", cancellable = false)
                    val token = generation
                    library.run({ it.undo() }, { if (token == generation) failed(it) }) {
                        if (it > 0) onChanged(null)
                        if (token == generation) finish(if (it > 0) "已还原 $it 项" else "没有可还原的记录")
                    }
                }
        )
    }

    private fun form() {
        val current = WebDavStore.load(host)
        val panel = LinearLayout(host).apply {
            orientation = LinearLayout.VERTICAL
            val margin = (20 * resources.displayMetrics.density).toInt()
            setPadding(margin, margin / 2, margin, 0)
            isSaveEnabled = false
            isSaveFromParentEnabled = false
            if (Build.VERSION.SDK_INT >= 26) importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
            if (Build.VERSION.SDK_INT >= 30) importantForContentCapture = View.IMPORTANT_FOR_CONTENT_CAPTURE_NO_EXCLUDE_DESCENDANTS
        }
        fun input(label: String, variation: Int, limit: Int, initial: String = "") = EditText(host).apply {
            id = View.generateViewId()
            hint = label
            isSingleLine = true
            inputType = InputType.TYPE_CLASS_TEXT or variation or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN or
                (if (variation == InputType.TYPE_TEXT_VARIATION_PASSWORD) EditorInfo.IME_ACTION_DONE else EditorInfo.IME_ACTION_NEXT)
            if (Build.VERSION.SDK_INT >= 26) imeOptions = imeOptions or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
            filters = arrayOf(InputFilter.LengthFilter(limit))
            isSaveEnabled = false
            if (initial.isNotEmpty()) setText(initial)
            if (television) {
                showSoftInputOnFocus = false
                setOnClickListener {
                    requestFocus()
                    host.getSystemService(InputMethodManager::class.java)?.showSoftInput(this, 0)
                }
            }
            panel.addView(this)
        }
        val url = input("HTTPS 地址或内网 HTTP（如 http://192.168.1.10:5244）", InputType.TYPE_TEXT_VARIATION_URI, 4096, current.url)
        val user = input("用户名（匿名留空）", InputType.TYPE_TEXT_VARIATION_NORMAL, 1024, current.username)
        val password = input("密码（加密保存）", InputType.TYPE_TEXT_VARIATION_PASSWORD, 4096).apply {
            transformationMethod = PasswordTransformationMethod.getInstance()
        }
        panel.addView(TextView(host).apply {
            text = "支持 HTTPS 地址或局域网内网 HTTP 地址。根目录默认读写 simple_live_app/backup.zip，密码加密保存在本机。"
        })
        val form = show(
            AlertDialog.Builder(host).setTitle("配置 WebDAV")
                .setView(ScrollView(host).apply { addView(panel) })
                .setNegativeButton("取消", null)
                .setPositiveButton("测试并保存", null),
            initialFocus = url,
        ) {
            password.text.clear()
            user.text.clear()
            url.text.clear()
        }
        val saveBtn = form.getButton(AlertDialog.BUTTON_POSITIVE)
        fun vertical(top: View, bottom: View) {
            top.nextFocusDownId = bottom.id
            bottom.nextFocusUpId = top.id
        }
        vertical(url, user)
        vertical(user, password)
        vertical(password, saveBtn)
        if (television) remoteNavigation(form)
        saveBtn.setOnClickListener {
            if (dialog !== form || !form.isShowing) return@setOnClickListener
            val address = url.text.toString().trim()
            val name = user.text.toString().trim()
            fun reject(field: EditText, message: String) {
                field.requestFocus()
                field.error = message
            }
            if (address.isEmpty()) return@setOnClickListener reject(url, "请输入 WebDAV 地址")
            if (name.isEmpty() && password.text.isNotEmpty()) {
                return@setOnClickListener reject(user, "匿名访问请同时清空用户名和密码")
            }
            if (name.isNotEmpty() && password.text.isEmpty()) {
                return@setOnClickListener reject(password, "请输入密码")
            }
            val encoded = Charsets.UTF_8.encode(CharBuffer.wrap(password.text))
            val secret = try {
                if (encoded.remaining() > 4096) return@setOnClickListener reject(password, "密码过长")
                ByteArray(encoded.remaining()).also { encoded.get(it) }
            } finally {
                if (encoded.hasArray()) encoded.array().fill(0)
            }
            password.text.clear()
            user.text.clear()
            url.text.clear()
            testAndSave(address, name, secret)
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

    private fun remoteNavigation(form: AlertDialog) {
        form.setOnKeyListener { _, key, event ->
            val current = form.currentFocus ?: return@setOnKeyListener false
            if (ViewCompat.getRootWindowInsets(current)?.isVisible(WindowInsetsCompat.Type.ime()) == true)
                return@setOnKeyListener false
            when (key) {
                KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN -> {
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
        val current = dialog
        dialog = null
        current?.dismiss()
    }
}
