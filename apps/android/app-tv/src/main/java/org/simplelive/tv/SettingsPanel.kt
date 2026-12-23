package org.simplelive.tv

import android.graphics.Color
import android.view.Gravity
import android.view.KeyEvent
import android.widget.LinearLayout
import android.widget.ScrollView
import org.simplelive.android.notice

/** 左边切换设置分组，右边直接修改播放偏好。仅在确认操作后启动登录、同步和迁移等流程。 */
@android.annotation.SuppressLint("ViewConstructor") // 仅由 MainActivity 在代码中提供设置和播放器。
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

    // 子窗口的取消回调保留菜单键支持。原焦点一直在页面上，无需重开设置或重新申请焦点。
    private val sections = buildList {
        add(Section("播放与弹幕"))
        add(Section("账号", listOf(
            "全平台账号" to "支持哔哩哔哩、斗鱼、虎牙和抖音账号管理（哔哩哔哩支持扫码登录，全部平台支持 Cookie 登录）。",
            "自动保存与验证" to "登录后自动加密保存到本机，每次启动自动验证，退出登录将一步清空。",
        ), "管理账号") { host.account.show {} })
        add(Section("局域网同步与导入", listOf(
            "局域网同步" to "请切换至首页顶部的「同步」栏目扫码或查看本机地址，离开栏目即停止监听。",
            "本地文件" to "从 JSON 列表或 ZIP 备份导入，确认预览后写入。",
            "撤销更改" to "可撤销最近一次列表更改。",
        ), "打开同步或导入") { host.sync.localMenu({}, openSync = { host.openSyncFromSettings() }) })
        add(Section("遥控器帮助", listOf(
            "浏览直播间" to "方向键移动，按确认键观看，长按卡片管理关注和历史。",
            "观看直播" to "按确认键打开控制栏，长按确认键切换弹幕。",
            "切换频道" to "按上、下键换台，按左键打开频道列表。",
            "快捷设置" to "观看时按右键或菜单键。按返回键先关闭浮层，再退出直播间。",
        )))
        add(Section("关于 Simple Live", listOf(
            "Simple Live · Android TV" to "版本 ${BuildConfig.VERSION_NAME}",
            "开源许可" to "GPL-3.0-only，依赖与许可见项目的第三方声明。",
            "直播内容" to "直播内容由各站点提供，请遵守平台规则。",
        )))
        add(Section("WebDAV 与备份", listOf(
            "WebDAV" to "连接服务器，预览远端与本机的列表，再选择上传或恢复。",
            "本地备份" to "将本机列表导出为 ZIP 文件，可在「局域网同步与导入」中恢复。",
        ), "管理备份") { host.dav.menu {} })
        add(Section("从旧版 TV 迁移", listOf(
            "本机升级" to "检查旧版保留的关注、观看历史和屏蔽词。合并前可预览，保留原文件。",
            "更换设备" to "请通过局域网同步或导入备份转移列表。",
        ), "检查旧版数据") { host.migration.preview() })
        add(Section("检查更新", listOf(
            "当前版本" to "${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})",
            "更新通道" to "仅检查 Android TV 正式版，不跨平台误报。",
        ), "检查更新") {
            val autoLabel = if (host.updates.state.autoCheck) "开" else "关"
            dialogs.pick("检查更新", listOf("立即检查更新", "启动时自动检查：$autoLabel")) { index ->
                if (index == 0) host.checkUpdates(manual = true)
                else {
                    val next = !host.updates.state.autoCheck
                    host.updates.setAutoCheck(next)
                    host.notice(if (next) "已开启启动时自动检查更新" else "已关闭启动时自动检查更新")
                }
            }
        })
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
                item.open?.invoke() ?: focusDetails()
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
        display(0)
    }

    private fun scroll(column: LinearLayout) = ScrollView(host).apply {
        isFocusable = false
        isSmoothScrollingEnabled = false
        scrollBarStyle = SCROLLBARS_INSIDE_INSET
        addView(column, FILL, WRAP)
    }

    private fun display(index: Int) {
        if (section == index) return
        if (section >= 0) navigation.getChildAt(section).isSelected = false
        section = index
        navigation.getChildAt(section).isSelected = true
        val item = sections[index]
        heading.text = item.title
        content.removeAllViews()
        details.scrollTo(0, 0)
        val reading = index != 0 && item.open == null
        val inset = if (reading) host.dp(12) else 0
        content.setPadding(inset, 0, inset, 0)
        details.setOnClickListener(if (reading) OnClickListener { focusSelection() } else null)
        details.isClickable = reading
        details.isFocusable = reading
        if (index == 0) return bindOptions()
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
            content.addView(host.action(item.button, click = item.open).apply { isSelected = true }, WRAP, WRAP)
        }
    }

    private fun pendingEdit(): () -> Boolean {
        val origin = findFocus()
        val current = dialogs.pending()
        return { current() && isShown && hasWindowFocus() && origin?.isFocused == true }
    }

    /** 只改同行的值和回调，保留当前焦点、滚动位置和返回路径。 */
    private fun bindOptions() {
        val options = settings.playbackOptions(dialogs, includeMigration = true, pending = ::pendingEdit) {
            if (isShown && section == 0) bindOptions()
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
        // 手机偏好导入和撤销由独立窗口写入，窗口关闭后重新读值。
        if (hasWindowFocus && isShown && section == 0) bindOptions()
    }

    private inner class OptionRow(index: Int) : LinearLayout(host) {
        private val title = host.label("", 15).apply {
            isSingleLine = false
            maxLines = 2
        }
        private val value = host.label("", 15, sky, bold = true)

        init {
            isFocusable = true
            minimumHeight = host.dp(41)
            gravity = Gravity.CENTER_VERTICAL
            background = host.box(0xff192c43.toInt(), 8)
            setPadding(host.dp(14), host.dp(6), host.dp(14), host.dp(6))
            addView(title, LayoutParams(0, WRAP, 1f))
            gap(8)
            addView(value, WRAP, WRAP)
            setOnFocusChangeListener { _, active ->
                if (active) lastOption = index
                background = host.box(if (active) Color.WHITE else 0xff192c43.toInt(), 8)
                title.setTextColor(if (active) ink else Color.WHITE)
                value.setTextColor(if (active) 0xff165679.toInt() else sky)
            }
        }

        fun bind(option: PlaybackOption) {
            title.text = option.title
            value.text = option.value
            contentDescription = option.label
            setOnClickListener { option.select() }
        }
    }

    fun focusSelection() {
        navigation.getChildAt(section).requestFocus()
    }

    private fun focusDetails() {
        if (section == 0) content.getChildAt(lastOption.coerceAtMost(content.childCount - 1)).requestFocus()
        else details.requestFocus()
    }

    fun back(): Boolean {
        if (!details.hasFocus()) return false
        focusSelection()
        return true
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN) {
            if (event.keyCode == KeyEvent.KEYCODE_DPAD_LEFT && back()) return true
            if (event.keyCode == KeyEvent.KEYCODE_DPAD_RIGHT && navigation.hasFocus()) {
                focusDetails()
                return true
            }
        }
        return super.dispatchKeyEvent(event)
    }
}
