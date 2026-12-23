package org.simplelive.android

import android.app.AlertDialog
import android.app.Dialog
import android.view.KeyEvent

/** 仅用户取消时回到电视设置。进入子页面、主动关闭和退后台都只会 dismiss。 */
internal fun Dialog.restoreParentOnCancel(parent: (() -> Unit)?, closeIfCurrent: () -> Boolean) {
    if (parent == null) return
    setOnKeyListener { dialog, code, event ->
        if (code != KeyEvent.KEYCODE_MENU) false else {
            if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) dialog.cancel()
            true
        }
    }
    if (this is AlertDialog) getButton(AlertDialog.BUTTON_NEGATIVE)?.setOnClickListener { cancel() }
    setOnCancelListener {
        // 取消通知可能排在 Activity.stop 或下一次打开同一菜单之后。
        if (closeIfCurrent()) parent()
    }
}
