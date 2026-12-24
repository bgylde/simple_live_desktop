package org.simplelive.android

import android.app.Activity
import android.app.AlertDialog
import android.app.Dialog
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
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import uniffi.simple_live_ffi.ImportSummary

/** 共享同步模块与具体平台（TV 自定义弹窗 / 手机原生弹窗）之间的 UI 适配层。 */
internal interface SyncDialogHandle {
    val dialog: Dialog
    val isShowing: Boolean
    fun dismiss()
    fun cancel()
    fun focusNegative()
    fun restoreParentOnCancel(parent: (() -> Unit)?, closeIfCurrent: () -> Boolean)
}

internal interface SyncDialogHost {
    fun showBusy(
        title: String,
        message: String = "",
        cancellable: Boolean = true,
        secure: Boolean = false,
        onCancel: (() -> Unit)? = null,
        onDismiss: () -> Unit = {},
    ): SyncDialogHandle

    fun showConfirm(
        title: String,
        message: String,
        positiveText: String? = null,
        negativeText: String = "取消",
        neutralText: String? = null,
        danger: Boolean = false,
        warning: Boolean = false,
        details: List<Pair<String, String>> = emptyList(),
        secure: Boolean = false,
        autoDismissOnPositive: Boolean = true,
        autoDismissOnNeutral: Boolean = true,
        onPositive: (() -> Unit)? = null,
        onNeutral: (() -> Unit)? = null,
        onDismiss: () -> Unit = {},
    ): SyncDialogHandle

    fun showChoices(
        title: String,
        items: List<String>,
        negativeText: String = "返回",
        secure: Boolean = false,
        onSelect: (Int) -> Unit,
        onDismiss: () -> Unit = {},
    ): SyncDialogHandle

    fun showImportPreview(
        title: String,
        prefix: String,
        summary: ImportSummary,
        preview: ImportPreview,
        onMerge: (() -> Unit)?,
        onReplace: ((String) -> Unit)?,
        onReview: (() -> Unit)?,
        onDismiss: () -> Unit = {},
    ): SyncDialogHandle

    fun showReviewRows(
        parent: SyncDialogHandle,
        rows: List<Int>,
        onDismiss: () -> Unit = {},
    ): SyncDialogHandle

    fun showWebDavForm(
        initialUrl: String,
        initialUser: String,
        television: Boolean,
        onValidateAndSubmit: (address: String, user: String, password: CharSequence, reject: (Int, String) -> Unit) -> Boolean,
        onDismiss: () -> Unit = {},
    ): SyncDialogHandle

    fun notify(message: String, long: Boolean = false)
}

/** 手机端默认实现：继续使用系统 AlertDialog 与 Toast，不改变 app-mobile 任何行为。 */
internal class PlatformSyncDialogHost(private val host: Activity) : SyncDialogHost {
    private class Handle(override val dialog: AlertDialog) : SyncDialogHandle {
        override val isShowing: Boolean get() = dialog.isShowing
        override fun dismiss() = dialog.dismiss()
        override fun cancel() = dialog.cancel()
        override fun focusNegative() {
            dialog.getButton(AlertDialog.BUTTON_NEGATIVE)?.requestFocus()
        }
        override fun restoreParentOnCancel(parent: (() -> Unit)?, closeIfCurrent: () -> Boolean) {
            dialog.restoreParentOnCancel(parent, closeIfCurrent)
        }
    }

    private fun present(
        builder: AlertDialog.Builder,
        secure: Boolean,
        initialFocus: View? = null,
        television: Boolean = false,
        onCancel: (() -> Unit)? = null,
        onDismiss: () -> Unit = {},
    ): Handle {
        val next = builder.create()
        if (secure) next.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        if (television && initialFocus != null) {
            next.window?.setSoftInputMode(
                WindowManager.LayoutParams.SOFT_INPUT_STATE_HIDDEN or
                    WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE
            )
        }
        if (onCancel != null) next.setOnCancelListener { onCancel() }
        next.setOnDismissListener { onDismiss() }
        next.show()
        when {
            initialFocus != null -> initialFocus.requestFocus()
            next.listView != null -> next.listView.requestFocus()
            else -> next.getButton(AlertDialog.BUTTON_NEGATIVE)?.requestFocus()
        }
        return Handle(next)
    }

    override fun showBusy(
        title: String,
        message: String,
        cancellable: Boolean,
        secure: Boolean,
        onCancel: (() -> Unit)?,
        onDismiss: () -> Unit,
    ): SyncDialogHandle {
        val builder = AlertDialog.Builder(host).setCancelable(cancellable)
        if (title.isNotBlank() && message.isNotBlank()) {
            builder.setTitle(title).setMessage(message)
        } else {
            builder.setMessage(message.ifBlank { title })
        }
        if (cancellable) builder.setNegativeButton("取消") { _, _ -> onCancel?.invoke() }
        return present(builder, secure = secure, onCancel = onCancel, onDismiss = onDismiss)
    }

    override fun showConfirm(
        title: String,
        message: String,
        positiveText: String?,
        negativeText: String,
        neutralText: String?,
        danger: Boolean,
        warning: Boolean,
        details: List<Pair<String, String>>,
        secure: Boolean,
        autoDismissOnPositive: Boolean,
        autoDismissOnNeutral: Boolean,
        onPositive: (() -> Unit)?,
        onNeutral: (() -> Unit)?,
        onDismiss: () -> Unit,
    ): SyncDialogHandle {
        val fullMessage = if (details.isEmpty()) message else buildString {
            details.forEach { (k, v) -> appendLine("$k：$v") }
            if (message.isNotBlank()) {
                appendLine()
                append(message)
            }
        }
        val builder = AlertDialog.Builder(host)
            .setTitle(title)
            .setMessage(fullMessage)
            .setNegativeButton(negativeText, null)
        if (neutralText != null) builder.setNeutralButton(neutralText, null)
        if (positiveText != null) builder.setPositiveButton(positiveText, null)
        val handle = present(builder, secure = secure, onDismiss = onDismiss)
        if (neutralText != null) {
            handle.dialog.getButton(AlertDialog.BUTTON_NEUTRAL)?.setOnClickListener {
                onNeutral?.invoke()
                if (autoDismissOnNeutral && handle.isShowing) handle.dismiss()
            }
        }
        if (positiveText != null) {
            handle.dialog.getButton(AlertDialog.BUTTON_POSITIVE)?.setOnClickListener {
                onPositive?.invoke()
                if (autoDismissOnPositive && handle.isShowing) handle.dismiss()
            }
        }
        handle.focusNegative()
        return handle
    }

    override fun showChoices(
        title: String,
        items: List<String>,
        negativeText: String,
        secure: Boolean,
        onSelect: (Int) -> Unit,
        onDismiss: () -> Unit,
    ): SyncDialogHandle {
        val builder = AlertDialog.Builder(host)
            .setTitle(title)
            .setItems(items.toTypedArray()) { _, index -> onSelect(index) }
            .setNegativeButton(negativeText, null)
        return present(builder, secure = secure, onDismiss = onDismiss)
    }

    override fun showImportPreview(
        title: String,
        prefix: String,
        summary: ImportSummary,
        preview: ImportPreview,
        onMerge: (() -> Unit)?,
        onReplace: ((String) -> Unit)?,
        onReview: (() -> Unit)?,
        onDismiss: () -> Unit,
    ): SyncDialogHandle {
        val builder = preview.builder(host, title, prefix)
        if (onMerge != null && preview.merge) builder.setPositiveButton("确认合并", null)
        val warning = preview.confirmation
        if (warning != null && onReplace != null) builder.setNeutralButton("整表覆盖…", null)
        val handle = present(builder, secure = false, onDismiss = onDismiss)
        if (onMerge != null && preview.merge) {
            handle.dialog.getButton(AlertDialog.BUTTON_POSITIVE)?.setOnClickListener {
                onMerge()
                if (handle.isShowing) handle.dismiss()
            }
        }
        if (warning != null && onReplace != null) {
            handle.dialog.getButton(AlertDialog.BUTTON_NEUTRAL)?.setOnClickListener {
                onReplace(warning)
            }
        } else if (preview.extraRows != null && onReview != null) {
            handle.dialog.getButton(AlertDialog.BUTTON_NEUTRAL)?.setOnClickListener {
                onReview()
            }
        }
        handle.focusNegative()
        return handle
    }

    override fun showReviewRows(
        parent: SyncDialogHandle,
        rows: List<Int>,
        onDismiss: () -> Unit,
    ): SyncDialogHandle {
        val pages = (rows.size + 19) / 20
        var page = 0
        fun text() = buildString {
            appendLine("第 ${page + 1} / $pages 页　共 ${rows.size} 项")
            val start = page * 20
            for (index in start until minOf(start + 20, rows.size)) {
                if (index > start) append(if ((index - start) % 4 == 0) "\n" else "　")
                append(rows[index])
            }
        }
        val builder = AlertDialog.Builder(host)
            .setTitle("待确认的来源序号")
            .setMessage(text())
            .setNegativeButton("返回预览", null)
            .apply {
                if (pages > 1) {
                    setNeutralButton("上一页", null)
                    setPositiveButton("下一页", null)
                }
            }
        val handle = present(builder, secure = true, onDismiss = onDismiss)
        val sheet = handle.dialog
        val back = sheet.getButton(AlertDialog.BUTTON_NEGATIVE)
        val previous = sheet.getButton(AlertDialog.BUTTON_NEUTRAL)
        val next = sheet.getButton(AlertDialog.BUTTON_POSITIVE)
        fun move(delta: Int) {
            page = (page + delta).coerceIn(0, pages - 1)
            sheet.setMessage(text())
            if ((page == 0 && previous.hasFocus()) || (page == pages - 1 && next.hasFocus())) back.requestFocus()
            previous.isEnabled = page > 0
            next.isEnabled = page < pages - 1
        }
        if (pages > 1) {
            previous.isEnabled = false
            previous.setOnClickListener { move(-1) }
            next.setOnClickListener { move(1) }
        }
        sheet.setOnKeyListener { _, key, event ->
            when (key) {
                KeyEvent.KEYCODE_MENU -> {
                    if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) sheet.dismiss()
                }
                KeyEvent.KEYCODE_PAGE_UP, KeyEvent.KEYCODE_PAGE_DOWN -> {
                    if (pages > 1 && event.action == KeyEvent.ACTION_DOWN)
                        move(if (key == KeyEvent.KEYCODE_PAGE_UP) -1 else 1)
                }
                else -> return@setOnKeyListener false
            }
            true
        }
        return handle
    }

    override fun showWebDavForm(
        initialUrl: String,
        initialUser: String,
        television: Boolean,
        onValidateAndSubmit: (String, String, CharSequence, (Int, String) -> Unit) -> Boolean,
        onDismiss: () -> Unit,
    ): SyncDialogHandle {
        val panel = LinearLayout(host).apply {
            orientation = LinearLayout.VERTICAL
            val margin = (20 * host.resources.displayMetrics.density).toInt()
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
        val url = input("HTTPS 地址或内网 HTTP（如 http://192.168.1.10:5244）", InputType.TYPE_TEXT_VARIATION_URI, 4096, initialUrl)
        val user = input("用户名（匿名留空）", InputType.TYPE_TEXT_VARIATION_NORMAL, 1024, initialUser)
        val password = input("密码（加密保存）", InputType.TYPE_TEXT_VARIATION_PASSWORD, 4096).apply {
            transformationMethod = PasswordTransformationMethod.getInstance()
        }
        val fields = listOf(url, user, password)
        panel.addView(TextView(host).apply {
            text = "支持 HTTPS 地址或局域网内网 HTTP 地址。根目录默认读写 simple_live_app/backup.zip，密码加密保存在本机。"
        })
        val handle = present(
            AlertDialog.Builder(host).setTitle("配置 WebDAV")
                .setView(ScrollView(host).apply { addView(panel) })
                .setNegativeButton("取消", null)
                .setPositiveButton("测试并保存", null),
            secure = true,
            initialFocus = url,
            television = television,
        ) {
            password.text.clear()
            user.text.clear()
            url.text.clear()
            onDismiss()
        }
        val form = handle.dialog
        val saveBtn = form.getButton(AlertDialog.BUTTON_POSITIVE)
        fun vertical(top: View, bottom: View) {
            top.nextFocusDownId = bottom.id
            bottom.nextFocusUpId = top.id
        }
        vertical(url, user)
        vertical(user, password)
        vertical(password, saveBtn)
        if (television) {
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
        saveBtn.setOnClickListener {
            if (!form.isShowing) return@setOnClickListener
            val ok = onValidateAndSubmit(url.text.toString(), user.text.toString(), password.text) { idx, msg ->
                val field = fields.getOrNull(idx) ?: return@onValidateAndSubmit
                field.requestFocus()
                field.error = msg
            }
            if (ok) {
                password.text.clear()
                user.text.clear()
                url.text.clear()
            }
        }
        return handle
    }

    override fun notify(message: String, long: Boolean) {
        host.notice(message, long)
    }
}
