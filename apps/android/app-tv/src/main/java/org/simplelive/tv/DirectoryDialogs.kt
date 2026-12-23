package org.simplelive.tv

import android.app.Activity
import android.app.AlertDialog
import android.text.InputFilter
import android.view.KeyEvent
import android.view.inputmethod.EditorInfo
import android.widget.EditText

/** 只有有效输入才关闭对话框，取消编辑不覆盖当前搜索结果。 */
internal fun Activity.directorySearch(site: String, keyword: String, submit: (String, Boolean) -> Unit): AlertDialog {
    val field = EditText(this).apply {
        filters = arrayOf(InputFilter.LengthFilter(256))
        setText(keyword)
        selectAll()
        hint = "主播名、关键词或房间号"
        isSingleLine = true
        imeOptions = EditorInfo.IME_ACTION_SEARCH
    }
    val dialog = AlertDialog.Builder(this).setTitle("搜索${sites[site]}").setView(field)
        .setNegativeButton("返回", null)
        .setNeutralButton("按房间号进入", null)
        .setPositiveButton("搜索", null).show()
    fun accept(direct: Boolean) {
        if (!dialog.isShowing) return
        val text = directoryInput(field.text.toString(), direct)
        if (text == null) {
            field.requestFocus()
            field.error = if (direct) "请输入当前站点的房间号" else "请输入主播名或关键词"
            return
        }
        dialog.dismiss()
        submit(text, direct)
    }
    dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener { accept(false) }
    dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener { accept(true) }
    field.setOnEditorActionListener { _, action, key ->
        when {
            action == EditorInfo.IME_ACTION_SEARCH || action == EditorInfo.IME_ACTION_DONE -> {
                accept(false)
                true
            }
            key?.keyCode == KeyEvent.KEYCODE_ENTER -> {
                if (key.action == KeyEvent.ACTION_UP && !key.isCanceled) accept(false)
                true
            }
            else -> false
        }
    }
    field.requestFocus()
    return dialog
}
