package org.simplelive.android

import android.app.AlertDialog
import android.content.Context
import android.view.KeyEvent
import android.view.WindowManager
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.ImportSummary

private const val INLINE_ROWS = 5
private const val PAGE_ROWS = 20

/** JSON、ZIP、局域网及 WebDAV 共用。能否写入由同一份 Rust 计划决定。 */
internal class ImportPreview(summary: ImportSummary) {
    val merge = summary.canMerge && summary.hasMergeChanges
    // 独立分组只统计整组。联合覆盖另计关注，分组表遗漏的关注沿用随附分组。
    private val impact = summary.overlayRemovals?.takeIf { summary.hasOverlayChanges }?.let { count ->
        when {
            summary.collection == Kind.TAGS ->
                "覆盖将移除 $count 个分组，只统计整组。\n来源未列出的成员关系会移除，不会取消关注。"
            summary.collection == Kind.FAVORITES && (summary.tagCount ?: 0) > 0 ->
                "覆盖预计移除 $count 项（关注与整组合计，不含成员关系）。\n" +
                    "来源关注表未列出的关注会取消。分组表优先，未列出的关注沿用自带分组，其余未列出的成员关系会移除。"
            summary.collection == Kind.FAVORITES ->
                "覆盖会取消来源未列出的 $count 项关注，并采用来源的添加时间和随附分组。"
            else -> "覆盖会替换冲突项并移除 $count 项本机记录。"
        }
    }
    val confirmation = impact?.let { "$it\n仅最近一次列表更改可撤销。" }
    private val writable = merge || impact != null
    val extraRows = summary.reviewRows.takeIf { it.size > INLINE_ROWS && impact == null }

    internal val message = with(summary) {
        buildString {
            appendLine("新增 $added　冲突 $conflicts（其中合并更新 $mergeUpdates）")
            appendLine("跳过 $skipped 项")
            appendLine("　来源内重复 $duplicates　与本机相同 $unchanged")
            appendLine("　损坏 $invalid　不支持 $unsupported")
            if (normalized > 0) appendLine("已规范化 $normalized 项站点别名或房间链接。")
            if (reviewRows.isNotEmpty()) {
                appendLine("待确认 ${reviewRows.size} 项，已计入不支持。")
                val prefix = if (reviewRows.size > INLINE_ROWS) "来源序号（前 $INLINE_ROWS 项）" else "来源序号"
                appendLine("$prefix ${reviewRows.take(INLINE_ROWS).joinToString("、")}")
                appendLine("请核对站点和房号，更正来源后再导入。")
            }
            tagCount?.let { appendLine("包含 $it 个分组。") }
            when (collection) {
                Kind.FAVORITES -> appendLine("合并已有关注时保留本机添加时间。")
                Kind.HISTORY -> {
                    appendLine("合并时保留较新的观看记录。")
                    if (localTimes > 0) appendLine("$localTimes 条历史无时区，按本地时间比较，保留原值。")
                }
                Kind.KEYWORDS -> appendLine("只导入普通屏蔽词，不更改正则。")
                Kind.TAGS -> if (merge) appendLine("合并只调整来源列出的成员，其他成员保留原分组。")
            }
            if (!canMerge) appendLine("合并后超过词表上限，请先整理。")
            else if (!hasMergeChanges && impact != null) appendLine("无需合并，仅覆盖会更改本机列表。")
            if (overlayRemovals == null) appendLine("来源为空、需转换或不完整，不能覆盖。")
            else if (impact != null) appendLine(impact)
            append(if (writable) "仅最近一次列表更改可撤销。" else "没有可写入的更改。")
        }
    }

    fun builder(context: Context, title: String, prefix: String = "") =
        AlertDialog.Builder(context).setTitle(title).setMessage(prefix + message)
            .setNegativeButton(if (writable) "取消" else "返回", null)
            .apply { if (extraRows != null) setNeutralButton("查看待确认", null) }
}

/** 只显示来源序号，不接管导入计划。独立窗口的返回键和系统返回手势都只关闭明细。 */
internal class ImportRows {
    var dialog: AlertDialog? = null
        private set

    fun bind(parent: AlertDialog, preview: ImportPreview) {
        val rows = preview.extraRows ?: return
        // 覆盖默认按钮的自动关闭行为，让原预览和确认计划在浏览时一直有效。
        parent.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener {
            if (!parent.isShowing || dialog != null) return@setOnClickListener
            val pages = (rows.size + PAGE_ROWS - 1) / PAGE_ROWS
            var page = 0
            fun text() = buildString {
                appendLine("第 ${page + 1} / $pages 页　共 ${rows.size} 项")
                val start = page * PAGE_ROWS
                for (index in start until minOf(start + PAGE_ROWS, rows.size)) {
                    if (index > start) append(if ((index - start) % 4 == 0) "\n" else "　")
                    append(rows[index])
                }
            }
            val sheet = AlertDialog.Builder(parent.context).setTitle("待确认的来源序号")
                .setMessage(text()).setNegativeButton("返回预览", null)
                .apply {
                    if (pages > 1) {
                        setNeutralButton("上一页", null)
                        setPositiveButton("下一页", null)
                    }
                }.create()
            dialog = sheet
            sheet.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
            sheet.setOnDismissListener {
                if (dialog === sheet) {
                    dialog = null
                    if (parent.isShowing) parent.getButton(AlertDialog.BUTTON_NEGATIVE).requestFocus()
                }
            }
            sheet.show()
            val back = sheet.getButton(AlertDialog.BUTTON_NEGATIVE)
            back.requestFocus()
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
        }
    }

    fun close() {
        dialog?.dismiss()
        dialog = null
    }
}
