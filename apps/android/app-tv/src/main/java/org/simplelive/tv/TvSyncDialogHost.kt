package org.simplelive.tv

import android.app.Activity
import android.app.Dialog
import android.text.InputType
import android.view.inputmethod.EditorInfo
import org.simplelive.android.ImportPreview
import org.simplelive.android.SyncDialogHandle
import org.simplelive.android.SyncDialogHost
import org.simplelive.android.notice
import org.simplelive.android.restoreParentOnCancel
import uniffi.simple_live_ffi.ImportSummary

/** TV 端同步与导入弹窗实现：全部渲染为自定义深色 TvModal 并接入 TvBanner 提示。 */
internal class TvSyncDialogHost(private val host: Activity) : SyncDialogHost {
    private class Handle(override val dialog: TvModal) : SyncDialogHandle {
        override val isShowing: Boolean get() = dialog.isShowing
        override fun dismiss() = dialog.dismiss()
        override fun cancel() = dialog.cancel()
        override fun focusNegative() {
            dialog.negativeButton?.requestFocus()
        }
        override fun restoreParentOnCancel(parent: (() -> Unit)?, closeIfCurrent: () -> Boolean) {
            dialog.restoreParentOnCancel(parent, closeIfCurrent)
        }
    }

    private fun present(modal: TvModal, onCancel: (() -> Unit)? = null, onDismiss: () -> Unit = {}): Handle {
        if (onCancel != null) modal.setOnCancelListener { onCancel() }
        modal.setOnDismissListener { onDismiss() }
        modal.show()
        return Handle(modal)
    }

    override fun showBusy(
        title: String,
        message: String,
        cancellable: Boolean,
        secure: Boolean,
        onCancel: (() -> Unit)?,
        onDismiss: () -> Unit,
    ): SyncDialogHandle {
        val modal = TvBusyModal(
            host = host,
            title = title,
            message = message,
            cancellable = cancellable,
            secure = secure,
            onCancelClick = onCancel,
        )
        return present(modal, onCancel = onCancel, onDismiss = onDismiss)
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
        val tone = when {
            danger -> TvConfirmModal.Tone.DANGER
            warning -> TvConfirmModal.Tone.WARNING
            else -> TvConfirmModal.Tone.NORMAL
        }
        val modal = TvConfirmModal(
            host = host,
            title = title,
            message = message,
            positiveText = positiveText,
            negativeText = negativeText,
            neutralText = neutralText,
            tone = tone,
            details = details,
            secure = secure,
            autoDismissOnPositive = autoDismissOnPositive,
            autoDismissOnNeutral = autoDismissOnNeutral,
            onPositive = onPositive,
            onNeutral = onNeutral,
        )
        return present(modal, onDismiss = onDismiss)
    }

    override fun showChoices(
        title: String,
        items: List<String>,
        negativeText: String,
        secure: Boolean,
        onSelect: (Int) -> Unit,
        onDismiss: () -> Unit,
    ): SyncDialogHandle {
        val choiceItems = items.map { label ->
            ChoiceItem(
                title = label,
                danger = label.startsWith("清除") || label.startsWith("覆盖"),
            )
        }
        lateinit var modal: TvChoiceModal
        modal = TvChoiceModal(
            host = host,
            title = title,
            items = choiceItems,
            onSelect = { index ->
                onSelect(index)
                if (modal.isShowing) modal.dismiss()
            },
        )
        if (secure) modal.window?.addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE)
        return present(modal, onDismiss = onDismiss)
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
        val stats = listOf(
            TvPreviewModal.StatCard("新增", summary.added.toString(), sky),
            TvPreviewModal.StatCard("冲突更新", summary.mergeUpdates.toString(), 0xff62e2b4.toInt()),
            TvPreviewModal.StatCard("跳过", summary.skipped.toString(), secondary),
            TvPreviewModal.StatCard(
                if (summary.overlayRemovals != null) "覆盖移除" else "待确认",
                (summary.overlayRemovals ?: summary.reviewRows.size).toString(),
                if ((summary.overlayRemovals ?: 0) > 0) warnTint else secondary,
            ),
        )
        val fullText = prefix + preview.message
        val neutralLabel = when {
            preview.confirmation != null && onReplace != null -> "整表覆盖…"
            preview.extraRows != null && onReview != null -> "查看待确认"
            else -> null
        }
        val neutralAction: (() -> Unit)? = when {
            preview.confirmation != null && onReplace != null -> { { onReplace(preview.confirmation!!) } }
            preview.extraRows != null && onReview != null -> onReview
            else -> null
        }
        val modal = TvPreviewModal(
            host = host,
            title = title,
            stats = stats,
            message = fullText,
            warning = preview.confirmation,
            positiveText = if (onMerge != null && preview.merge) "确认合并" else null,
            negativeText = if (preview.merge || preview.confirmation != null) "取消" else "返回",
            neutralText = neutralLabel,
            autoDismissOnNeutral = false,
            onPositive = onMerge,
            onNeutral = neutralAction,
        )
        return present(modal, onDismiss = onDismiss)
    }

    override fun showReviewRows(
        parent: SyncDialogHandle,
        rows: List<Int>,
        onDismiss: () -> Unit,
    ): SyncDialogHandle {
        val modal = TvPagedGridModal(
            host = host,
            title = "待确认的来源序号",
            rows = rows,
            pageSize = 20,
            secure = true,
        )
        return present(modal, onDismiss = onDismiss)
    }

    override fun showWebDavForm(
        initialUrl: String,
        initialUser: String,
        television: Boolean,
        onValidateAndSubmit: (String, String, CharSequence, (Int, String) -> Unit) -> Boolean,
        onDismiss: () -> Unit,
    ): SyncDialogHandle {
        val modal = TvFormModal(
            host = host,
            title = "配置 WebDAV",
            subtitle = "支持 HTTPS 地址或局域网内网 HTTP 地址（如 http://192.168.1.10:5244）",
            helperNote = "根目录默认读写 simple_live_app/backup.zip，密码加密保存在本机。推荐在手机端配置后通过「同步」栏目局域网一键推送。",
            fields = listOf(
                TvFormModal.FieldSpec(
                    label = "服务器地址",
                    hint = "HTTPS 地址或内网 HTTP",
                    initial = initialUrl,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
                    maxLength = 4096,
                    imeAction = EditorInfo.IME_ACTION_NEXT,
                ),
                TvFormModal.FieldSpec(
                    label = "用户名（匿名留空）",
                    hint = "用户名",
                    initial = initialUser,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_NORMAL,
                    maxLength = 1024,
                    imeAction = EditorInfo.IME_ACTION_NEXT,
                ),
                TvFormModal.FieldSpec(
                    label = "密码（加密保存）",
                    hint = "密码或应用专用口令",
                    inputType = InputType.TYPE_CLASS_TEXT,
                    password = true,
                    maxLength = 4096,
                    imeAction = EditorInfo.IME_ACTION_DONE,
                ),
            ),
            positiveText = "测试并保存",
            negativeText = "取消",
            secure = true,
            onSubmit = { form, _ ->
                val urlText = form.fieldView(0)?.text?.toString().orEmpty()
                val userText = form.fieldView(1)?.text?.toString().orEmpty()
                val passChars = form.fieldView(2)?.text ?: ""
                onValidateAndSubmit(urlText, userText, passChars) { idx, msg ->
                    form.setFieldError(idx, msg)
                }
            },
        )
        return present(modal, onDismiss = onDismiss)
    }

    override fun notify(message: String, long: Boolean) {
        host.notice(message, long)
    }
}
