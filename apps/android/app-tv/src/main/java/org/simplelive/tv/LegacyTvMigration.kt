package org.simplelive.tv

import java.io.File
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.LegacyTvPlan
import uniffi.simple_live_ffi.LegacyTvSummary
import uniffi.simple_live_ffi.LiveException

/** 只在遥控器明确选择迁移时读取。目录不接受 Intent、文件选择器或网络输入。 */
internal class LegacyTvMigration(
    private val host: MainActivity,
    private val library: Library,
    private val directory: File = File(host.applicationInfo.dataDir, "app_flutter"),
    private val changed: (Kind?) -> Unit
) {
    internal var visibleDialog: TvModal? = null
        private set
    private var pending: LegacyTvPlan? = null

    fun stop() {
        val active = visibleDialog
        visibleDialog = null
        pending?.close()
        pending = null
        active?.dismiss()
    }

    private fun show(dialog: TvModal): TvModal {
        val previous = visibleDialog
        visibleDialog = dialog
        previous?.dismiss()
        dialog.setOnDismissListener { if (visibleDialog === dialog) stop() }
        dialog.show()
        return dialog
    }

    private fun message(title: String, body: String, tone: TvConfirmModal.Tone = TvConfirmModal.Tone.NORMAL) {
        show(
            TvConfirmModal(
                host = host,
                title = title,
                message = body,
                negativeText = "关闭",
                tone = tone,
            )
        )
    }

    private fun active(dialog: TvModal) = visibleDialog === dialog && dialog.isShowing

    fun preview() {
        stop()
        val reading = show(TvBusyModal(host, "从旧版 TV 迁移", "正在读取本机旧版列表…", cancellable = true))
        library.run({ it.previewLegacyTv(directory.path) }, { error ->
            if (active(reading)) {
                if (error is LiveException.NotFound) {
                    message(
                        "未找到旧版 TV 列表",
                        "仅能读取同一应用覆盖升级后保留的数据。跨设备可使用局域网同步或备份导入。",
                    )
                } else {
                    message(
                        "无法读取旧版列表",
                        "文件不完整、格式不兼容或存储不可用。未更改任何列表，旧版文件已保留。",
                        tone = TvConfirmModal.Tone.WARNING,
                    )
                }
            }
        }, { it.plan.close() }) { summary ->
            if (!active(reading)) summary.plan.close() else confirm(summary)
        }
    }

    private fun confirm(summary: LegacyTvSummary) = with(summary) {
        val total = favorites + history + updatedHistory + keywords
        val text = "新增关注 $favorites 项、历史 $history 项、屏蔽词 $keywords 项，更新历史 $updatedHistory 项。\n" +
            "重复或保留本地 $skipped 项，正则等不支持 $unsupported 项。\n" +
            "冲突 $conflicts 项已计入上述结果。保留本地关注，历史取较新记录。\n\n" +
            "保留旧文件，跳过账号和设置。仅最近一次列表更改可撤销。"
        if (total == 0) {
            plan.close()
            message("没有可合并的记录", text)
        } else {
            pending = plan
            val stats = listOf(
                TvPreviewModal.StatCard("关注", favorites.toString(), sky),
                TvPreviewModal.StatCard("历史", (history + updatedHistory).toString(), 0xff62e2b4.toInt()),
                TvPreviewModal.StatCard("屏蔽词", keywords.toString(), sky),
                TvPreviewModal.StatCard("跳过/不支持", (skipped + unsupported).toString(), secondary),
            )
            lateinit var modal: TvPreviewModal
            modal = TvPreviewModal(
                host = host,
                title = "旧版 TV · 迁移预览",
                stats = stats,
                message = text,
                positiveText = "合并 $total 项",
                negativeText = "取消",
                onPositive = {
                    if (modal === visibleDialog && pending === plan) {
                        pending = null
                        val affected = when {
                            favorites > 0 && history + updatedHistory > 0 -> null
                            favorites > 0 -> Kind.FAVORITES
                            history + updatedHistory > 0 -> Kind.HISTORY
                            else -> Kind.KEYWORDS
                        }
                        merge(plan, affected)
                    }
                },
            )
            show(modal)
        }
    }

    private fun merge(plan: LegacyTvPlan, affected: Kind?) {
        val writing = show(TvBusyModal(host, "正在合并列表", "正在写入本地数据库，请勿退出…", cancellable = false))
        library.run({ db -> plan.use { db.mergeLegacyTv(it) } }, {
            if (active(writing)) {
                message(
                    "迁移未完成",
                    "列表已变化或存储不可用。请重新预览，本次未写入任何记录。",
                    tone = TvConfirmModal.Tone.WARNING,
                )
            }
        }) { count ->
            if (count > 0) changed(affected)
            if (active(writing)) {
                message(
                    "已合并 $count 项",
                    "如需还原，请在顶部「同步」栏目选择「撤销上次同步或导入」。",
                )
            }
        }
    }
}
