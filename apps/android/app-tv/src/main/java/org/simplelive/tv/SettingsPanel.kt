package org.simplelive.tv

import android.graphics.Color
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.simplelive.android.UpdateUiState
import org.simplelive.android.notice

/** 左边切换设置分组，右边直接修改播放偏好、管理四平台账号与检查更新。 */
@android.annotation.SuppressLint("ViewConstructor")
internal class SettingsPanel(
    private val host: MainActivity,
    private val settings: Preferences,
    private val dialogs: TvDialogs,
    playDemo: (String) -> Unit,
) : LinearLayout(host) {
    private class Section(
        val title: String,
        val lines: List<Pair<String, String>> = emptyList(),
        val button: String? = null,
        val open: (() -> Unit)? = null,
    )

    private val accountSection = TvAccountSection(host, dialogs) { focusSelection() }
    private var updateStatusView: TextView? = null
    private var updateAutoRow: LinearLayout? = null
    private var updateAutoPill: TextView? = null
    private val updateListener: (UpdateUiState) -> Unit = { state ->
        if (section == UPDATE_INDEX) renderUpdateState(state)
    }

    private val sections = buildList {
        add(Section("播放与弹幕"))
        add(Section("账号"))
        add(Section("同步与备份", listOf(
            "统一同步" to "局域网双向同步、WebDAV 云同步与本地 ZIP 备份已统一收口到首页顶部「同步」栏目。",
            "WebDAV 与自动同步" to "支持 HTTPS 与内网 HTTP，凭据加密保存，可一键双向同步或开启自动同步。",
        ), "前往同步栏目") { host.openSyncFromSettings() })
        add(Section("遥控器帮助", listOf(
            "浏览直播间" to "方向键移动，按确认键观看，长按卡片管理关注和历史。",
            "观看直播" to "按确认键打开控制栏，长按确认键切换弹幕。",
            "切换频道" to "按上、下键换台，按左键打开左侧频道抽屉。",
            "快捷设置" to "观看时按右键或菜单键打开右侧抽屉，支持边看弹幕边连调多项。",
        )))
        add(Section("关于 Simple Live", listOf(
            "Simple Live · Android TV" to "版本 ${BuildConfig.VERSION_NAME}",
            "开源许可" to "GPL-3.0-only，依赖与许可见项目的第三方声明。",
            "直播内容" to "直播内容由各站点提供，请遵守平台规则。",
        )))
        add(Section("从旧版 TV 迁移", listOf(
            "本机升级" to "检查旧版保留的关注、观看历史和屏蔽词。合并前可预览，保留原文件。",
            "更换设备" to "请通过局域网同步或导入备份转移列表。",
        ), "检查旧版数据") { host.migration.preview() })
        add(Section("检查更新"))
        fun sample(title: String, name: String) {
            add(Section("本地测试 · $title", listOf(
                "本地样片" to "播放应用内置的 $title 样片，检查解码和画面输出。",
            ), "播放样片") { playDemo(name) })
        }
        if (BuildConfig.DEBUG) {
            sample("FLV", "flv")
            sample("HLS", "hls")
        }
    }

    private companion object {
        const val PLAYBACK_INDEX = 0
        const val ACCOUNT_INDEX = 1
        const val UPDATE_INDEX = 6
    }

    private val navigation = host.column()
    private val heading = host.label("", 19, bold = true)
    private val content = host.column()
    private val details = scroll(content)
    private var section = -1
    private var lastOption = 0

    init {
        orientation = HORIZONTAL
        setPadding(host.dp(6), host.dp(12), host.dp(6), host.dp(18))
        sections.forEachIndexed { index, item ->
            val button = host.action(item.title) {
                display(index)
                when (index) {
                    PLAYBACK_INDEX, ACCOUNT_INDEX, UPDATE_INDEX -> focusDetails()
                    else -> item.open?.invoke() ?: focusDetails()
                }
            }.apply {
                gravity = Gravity.START or Gravity.CENTER_VERTICAL
                isSingleLine = false
                maxLines = 2
                setPadding(host.dp(13), host.dp(7), host.dp(13), host.dp(7))
                setOnFocusChangeListener { _, active -> if (active) display(index) }
            }
            navigation.addView(button, LayoutParams(FILL, WRAP).apply { bottomMargin = host.dp(4) })
        }
        addView(host.column().apply {
            addView(host.label("设置", 20, bold = true).apply { setPadding(host.dp(13), 0, 0, 0) },
                FILL, host.dp(46))
            addView(scroll(navigation), FILL, FILL)
        }, LayoutParams(0, FILL, 0.29f))
        gap(18)
        addView(host.column().apply {
            background = host.box(0xff101f33.toInt(), 14)
            setPadding(host.dp(18), host.dp(4), host.dp(18), host.dp(14))
            addView(heading, FILL, host.dp(48))
            addView(details, FILL, FILL)
        }, LayoutParams(0, FILL, 0.71f))
        details.setOnFocusChangeListener { _, active ->
            details.background = if (active) host.box(0xff192c43.toInt(), 9, sky) else null
        }
        host.updates.addListener(updateListener)
        display(0)
    }

    override fun onDetachedFromWindow() {
        accountSection.stop()
        host.updates.removeListener(updateListener)
        super.onDetachedFromWindow()
    }

    fun cleanup() {
        accountSection.stop()
        host.updates.removeListener(updateListener)
    }

    private fun scroll(column: LinearLayout) = ScrollView(host).apply {
        isFocusable = false
        isSmoothScrollingEnabled = false
        scrollBarStyle = SCROLLBARS_INSIDE_INSET
        addView(column, FILL, WRAP)
    }

    private fun display(index: Int) {
        if (section == index) return
        if (section == ACCOUNT_INDEX) accountSection.stop()
        if (section >= 0) navigation.getChildAt(section).isSelected = false
        section = index
        navigation.getChildAt(section).isSelected = true
        val item = sections[index]
        heading.text = item.title
        content.removeAllViews()
        updateStatusView = null
        updateAutoRow = null
        updateAutoPill = null
        details.scrollTo(0, 0)
        val reading = index !in listOf(PLAYBACK_INDEX, ACCOUNT_INDEX, UPDATE_INDEX) && item.open == null
        val inset = if (reading) host.dp(12) else 0
        content.setPadding(inset, 0, inset, 0)
        details.setOnClickListener(if (reading) OnClickListener { focusSelection() } else null)
        details.isClickable = reading
        details.isFocusable = reading
        when (index) {
            PLAYBACK_INDEX -> bindOptions()
            ACCOUNT_INDEX -> {
                content.addView(accountSection, FILL, WRAP)
                accountSection.start()
            }
            UPDATE_INDEX -> bindUpdates()
            else -> {
                for ((title, description) in item.lines) {
                    content.gap(12)
                    content.addView(host.label(title, 16, sky, bold = true))
                    content.gap(5)
                    content.addView(host.label(description, 15).apply {
                        isSingleLine = false
                        setLineSpacing(host.dp(3).toFloat(), 1f)
                    })
                    content.gap(8)
                }
                if (item.open != null && item.button != null) {
                    content.gap(14)
                    content.addView(host.modalButton(item.button, primary = true, click = item.open), WRAP, WRAP)
                }
            }
        }
    }

    private fun bindUpdates() {
        content.gap(8)
        content.addView(host.label("当前版本", 16, sky, bold = true))
        content.gap(4)
        content.addView(host.label("${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})", 15))
        content.gap(12)
        content.addView(host.label("更新通道", 16, sky, bold = true))
        content.gap(4)
        content.addView(host.label("仅检查 Android TV 正式版。发现新版本后，可直接在电视上下载并安装。", 15).apply {
            isSingleLine = false
        })
        content.gap(12)
        val statusTv = host.label("", 14, secondary).apply {
            isSingleLine = false
            background = host.box(panelSurface, 10, panelBorder, 1)
            setPadding(host.dp(14), host.dp(10), host.dp(14), host.dp(10))
        }
        updateStatusView = statusTv
        content.addView(statusTv, FILL, WRAP)
        content.gap(14)

        val autoRow = host.row().apply {
            isFocusable = true
            minimumHeight = host.dp(44)
            setPadding(host.dp(14), host.dp(8), host.dp(14), host.dp(8))
            val titleTv = host.label("启动时自动检查更新", 15, Color.WHITE, bold = true)
            val pill = host.switchPill(host.updates.state.autoCheck)
            updateAutoPill = pill
            addView(titleTv, LayoutParams(0, WRAP, 1f))
            addView(pill, WRAP, WRAP)
            fun style(focused: Boolean) {
                background = host.box(if (focused) Color.WHITE else panelSurface, 10, if (focused) Color.WHITE else panelBorder, 1)
                titleTv.setTextColor(if (focused) ink else Color.WHITE)
                updateSwitchPill(pill, host.updates.state.autoCheck, focused)
            }
            style(false)
            setOnFocusChangeListener { _, active -> style(active) }
            setOnClickListener {
                val next = !host.updates.state.autoCheck
                host.updates.setAutoCheck(next)
                updateSwitchPill(pill, next, isFocused)
                host.notice(if (next) "已开启启动时自动检查更新" else "已关闭启动时自动检查更新")
            }
        }
        updateAutoRow = autoRow
        content.addView(autoRow, FILL, WRAP)
        content.gap(12)
        val checkBtn = host.modalButton("立即检查更新", primary = true) { host.checkUpdates(manual = true) }.apply {
            tag = "check_update_now"
        }
        content.addView(checkBtn, WRAP, WRAP)
        renderUpdateState(host.updates.state)
    }

    private fun renderUpdateState(state: UpdateUiState) {
        val tv = updateStatusView ?: return
        val statusText = when {
            state.checking -> "正在检查新版本…"
            !state.status.isNullOrBlank() -> state.status
            else -> "尚未手动检查，可点击下方按钮立即检查。"
        }
        tv.text = statusText
        tv.setTextColor(if (state.prompt != null) sky else secondary)
        val row = updateAutoRow
        val pill = updateAutoPill
        if (row != null && pill != null) updateSwitchPill(pill, state.autoCheck, row.isFocused)
    }

    private fun pendingEdit(): () -> Boolean {
        val origin = findFocus()
        val current = dialogs.pending()
        return { current() && isShown && hasWindowFocus() && origin?.isFocused == true }
    }

    /** 只改同行的值和回调，保留当前焦点、滚动位置和返回路径。 */
    private fun bindOptions() {
        val options = settings.playbackOptions(dialogs, includeMigration = true, pending = ::pendingEdit) {
            if (isShown && section == PLAYBACK_INDEX) bindOptions()
        }
        options.forEachIndexed { index, option ->
            val row = content.getChildAt(index) as? OptionRow ?: OptionRow(index).also {
                content.addView(it, LayoutParams(FILL, WRAP).apply { bottomMargin = host.dp(4) })
            }
            row.bind(option)
        }
        if (content.childCount > options.size) content.removeViews(options.size, content.childCount - options.size)
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (hasWindowFocus && isShown && section == PLAYBACK_INDEX) bindOptions()
    }

    private inner class OptionRow(index: Int) : LinearLayout(host) {
        private val title = host.label("", 15).apply {
            isSingleLine = false
            maxLines = 2
        }
        private val pill = host.switchPill(false)
        private val value = host.label("", 15, sky, bold = true)
        private val arrow = host.label("›", 18, secondary, bold = true).apply {
            setPadding(host.dp(6), 0, 0, 0)
        }
        private var currentOption: PlaybackOption? = null

        init {
            isFocusable = true
            minimumHeight = host.dp(43)
            gravity = Gravity.CENTER_VERTICAL
            background = host.box(0xff192c43.toInt(), 8)
            setPadding(host.dp(14), host.dp(6), host.dp(14), host.dp(6))
            addView(title, LayoutParams(0, WRAP, 1f))
            gap(8)
            addView(pill, WRAP, WRAP)
            addView(value, WRAP, WRAP)
            addView(arrow, WRAP, WRAP)
            setOnFocusChangeListener { _, active ->
                if (active) lastOption = index
                applyStyle(active)
            }
        }

        private fun applyStyle(active: Boolean) {
            background = host.box(if (active) Color.WHITE else 0xff192c43.toInt(), 8)
            title.setTextColor(if (active) ink else Color.WHITE)
            value.setTextColor(if (active) 0xff165679.toInt() else sky)
            arrow.setTextColor(if (active) 0xff165679.toInt() else secondary)
            currentOption?.let { if (it.isSwitch) updateSwitchPill(pill, it.checked, active) }
        }

        fun bind(option: PlaybackOption) {
            currentOption = option
            title.text = option.title
            if (option.isSwitch) {
                pill.visibility = VISIBLE
                value.visibility = GONE
                arrow.visibility = GONE
                updateSwitchPill(pill, option.checked, isFocused)
            } else {
                pill.visibility = GONE
                if (!option.value.isNullOrBlank()) {
                    value.visibility = VISIBLE
                    value.text = option.value
                } else {
                    value.visibility = GONE
                }
                arrow.visibility = if (option.hasSubmenu) VISIBLE else GONE
            }
            contentDescription = option.label
            setOnClickListener { option.select() }
            applyStyle(isFocused)
        }
    }

    fun focusSelection() {
        navigation.getChildAt(section).requestFocus()
    }

    private fun focusDetails() {
        when (section) {
            PLAYBACK_INDEX -> content.getChildAt(lastOption.coerceAtMost(content.childCount - 1))?.requestFocus()
            ACCOUNT_INDEX -> accountSection.focusPrimary()
            UPDATE_INDEX -> updateAutoRow?.requestFocus() ?: details.requestFocus()
            else -> details.requestFocus()
        }
    }

    fun back(): Boolean {
        if (!details.hasFocus()) return false
        if (section == ACCOUNT_INDEX && accountSection.back()) return true
        focusSelection()
        return true
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN) {
            if (event.keyCode == KeyEvent.KEYCODE_DPAD_LEFT && details.hasFocus()) {
                val tag = findFocus()?.tag?.toString()
                // In 2-column account cards, let left move from right column card to left column card.
                if (section == ACCOUNT_INDEX && !accountSection.inDetail && (tag == "site_douyu" || tag == "site_douyin")) {
                    return super.dispatchKeyEvent(event)
                }
                if (back()) return true
            }
            if (event.keyCode == KeyEvent.KEYCODE_DPAD_RIGHT && navigation.hasFocus()) {
                focusDetails()
                return true
            }
        }
        return super.dispatchKeyEvent(event)
    }
}
