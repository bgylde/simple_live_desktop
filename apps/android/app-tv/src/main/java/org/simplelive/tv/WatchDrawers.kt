package org.simplelive.tv

import android.app.Activity
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import org.simplelive.danmaku.overlayEmoji
import uniffi.simple_live_ffi.RoomInfo

/**
 * 观看页双侧半透明抽屉（View 叠加层，非独立 Window）。
 * 避免 SurfaceView 窗口焦点抖动，并支持同抽屉内页面栈与弹幕样式实时预览。
 */
@android.annotation.SuppressLint("ViewConstructor")
internal class WatchDrawerHost(
    private val host: Activity,
    private val onClosed: () -> Unit,
) : FrameLayout(host) {
    enum class Side { LEFT, RIGHT }

    data class DrawerEntry(
        val title: String,
        val subtitle: String? = null,
        val value: String? = null,
        val isSwitch: Boolean = false,
        val checked: Boolean = false,
        val selected: Boolean = false,
        val hasSubmenu: Boolean = false,
        val onClick: () -> Unit,
    ) {
        val label: String
            get() = if (value.isNullOrBlank()) title else "$title　$value"
    }

    private class Page(
        val title: String,
        val subtitle: String?,
        val entriesProvider: () -> List<DrawerEntry>,
        var focusedIndex: Int = 0,
    )

    private val dim = View(host).apply {
        isClickable = true
        setOnClickListener { close(restore = true) }
    }
    private val panel = host.column()
    private val headerBack = host.label("‹", 24, sky, bold = true).apply {
        setPadding(0, 0, host.dp(8), 0)
        visibility = GONE
    }
    private val headerTitle = host.label("", 19, Color.WHITE, bold = true)
    private val headerSubtitle = host.label("", 12, secondary)
    private val list = RecyclerView(host).apply {
        layoutManager = LinearLayoutManager(host)
        itemAnimator = null
        overScrollMode = View.OVER_SCROLL_NEVER
    }
    private val footerHint = host.label("", 12, 0xff8ea6c7.toInt()).apply {
        gravity = Gravity.CENTER
        setPadding(0, host.dp(10), 0, 0)
    }

    private val stack = mutableListOf<Page>()
    private var channels: List<RoomInfo> = emptyList()
    private var currentRoomKey: String? = null
    private var demoChannels = false
    private var onPickChannel: ((RoomInfo) -> Unit)? = null
    private var restoreCallback: (() -> Unit)? = null
    private var currentEntries: List<DrawerEntry> = emptyList()
    private var focusedChannelIndex = 0

    var side: Side? = null
        private set
    val isOpen: Boolean get() = side != null && visibility == VISIBLE
    val currentTitle: String get() = headerTitle.text?.toString().orEmpty()
    val itemCount: Int
        get() = when (side) {
            Side.LEFT -> channels.size
            Side.RIGHT -> currentEntries.size
            null -> 0
        }

    init {
        visibility = GONE
        isFocusable = false
        addView(dim, FILL, FILL)
        val headerRow = host.row().apply {
            addView(headerBack)
            addView(host.column().apply {
                addView(headerTitle, FILL, WRAP)
                addView(headerSubtitle, FILL, WRAP)
            }, LinearLayout.LayoutParams(0, WRAP, 1f))
        }
        panel.addView(headerRow, FILL, WRAP)
        panel.gap(12)
        panel.addView(View(host).apply { setBackgroundColor(0xff233a59.toInt()) }, FILL, host.dp(1))
        panel.gap(10)
        panel.addView(list, LinearLayout.LayoutParams(FILL, 0, 1f))
        panel.addView(View(host).apply { setBackgroundColor(0xff1e324d.toInt()) }, FILL, host.dp(1))
        panel.addView(footerHint, FILL, WRAP)
        addView(panel, LayoutParams(host.dp(360), FILL, Gravity.START))
    }

    fun openChannels(
        title: String,
        rooms: List<RoomInfo>,
        currentKey: String?,
        demo: Boolean,
        restore: (() -> Unit)? = null,
        onPick: (RoomInfo) -> Unit,
    ) {
        stack.clear()
        channels = rooms
        currentRoomKey = currentKey
        demoChannels = demo
        onPickChannel = onPick
        restoreCallback = restore
        side = Side.LEFT

        dim.background = GradientDrawable(
            GradientDrawable.Orientation.LEFT_RIGHT,
            intArrayOf(0x9a040a14.toInt(), 0x22040a14.toInt(), Color.TRANSPARENT),
        )
        panel.background = GradientDrawable(
            GradientDrawable.Orientation.LEFT_RIGHT,
            intArrayOf(0xf70a1627.toInt(), 0xed0d1d33.toInt()),
        )
        panel.setPadding(host.dp(20), host.dp(22), host.dp(16), host.dp(16))
        panel.layoutParams = LayoutParams(minOf(host.dp(370), (resources.displayMetrics.widthPixels * 0.37f).toInt()), FILL, Gravity.START)

        headerBack.visibility = GONE
        headerTitle.text = title
        headerSubtitle.visibility = VISIBLE
        headerSubtitle.text = "共 ${rooms.size} 个频道"
        footerHint.text = "确认键切台 · 右键 / 返回关闭"

        val startIdx = rooms.indexOfFirst { it.key == currentKey }.coerceAtLeast(0)
        focusedChannelIndex = startIdx
        list.adapter = ChannelAdapter()
        visibility = VISIBLE
        focusPosition(startIdx)
    }

    fun openRightMenu(
        title: String,
        subtitle: String? = null,
        initialIndex: Int = 0,
        restore: (() -> Unit)? = null,
        entriesProvider: () -> List<DrawerEntry>,
    ) {
        channels = emptyList()
        onPickChannel = null
        restoreCallback = restore
        stack.clear()
        side = Side.RIGHT

        dim.background = GradientDrawable(
            GradientDrawable.Orientation.RIGHT_LEFT,
            intArrayOf(0x96040a14.toInt(), 0x1c040a14.toInt(), Color.TRANSPARENT),
        )
        panel.background = GradientDrawable(
            GradientDrawable.Orientation.RIGHT_LEFT,
            intArrayOf(0xf70a1627.toInt(), 0xed0d1d33.toInt()),
        )
        panel.setPadding(host.dp(18), host.dp(22), host.dp(22), host.dp(16))
        panel.layoutParams = LayoutParams(minOf(host.dp(400), (resources.displayMetrics.widthPixels * 0.40f).toInt()), FILL, Gravity.END)

        pushPage(title, subtitle, initialIndex, entriesProvider)
        visibility = VISIBLE
    }

    fun pushPage(
        title: String,
        subtitle: String? = null,
        initialIndex: Int = 0,
        entriesProvider: () -> List<DrawerEntry>,
    ) {
        val page = Page(title, subtitle, entriesProvider, initialIndex.coerceAtLeast(0))
        stack.add(page)
        renderTopPage(focusTarget = page.focusedIndex)
    }

    fun refreshCurrent() {
        if (!isOpen || side != Side.RIGHT) return
        val top = stack.lastOrNull() ?: return
        val keep = top.focusedIndex
        currentEntries = top.entriesProvider()
        (list.adapter as? EntryAdapter)?.notifyDataSetChanged() ?: run {
            list.adapter = EntryAdapter()
        }
        val clamped = keep.coerceIn(0, (currentEntries.size - 1).coerceAtLeast(0))
        top.focusedIndex = clamped
        list.post {
            if (isOpen && stack.lastOrNull() === top && list.findFocus() == null) {
                list.findViewHolderForAdapterPosition(clamped)?.itemView?.requestFocus()
            }
        }
    }

    fun popPage(): Boolean {
        if (!isOpen || side != Side.RIGHT || stack.size <= 1) return false
        stack.removeAt(stack.lastIndex)
        val previous = stack.last()
        renderTopPage(focusTarget = previous.focusedIndex)
        return true
    }

    private fun renderTopPage(focusTarget: Int) {
        val top = stack.lastOrNull() ?: return
        currentEntries = top.entriesProvider()
        headerBack.visibility = if (stack.size > 1) VISIBLE else GONE
        headerTitle.text = top.title
        if (!top.subtitle.isNullOrBlank()) {
            headerSubtitle.visibility = VISIBLE
            headerSubtitle.text = top.subtitle
        } else {
            headerSubtitle.visibility = GONE
        }
        footerHint.text = if (stack.size > 1) {
            "确认键选择 · 左键 / 返回上一级"
        } else {
            "确认键调整 · 返回 / 菜单关闭"
        }
        list.adapter = EntryAdapter()
        val target = focusTarget.coerceIn(0, (currentEntries.size - 1).coerceAtLeast(0))
        top.focusedIndex = target
        focusPosition(target)
    }

    private fun focusPosition(position: Int) {
        if (itemCount <= 0) return
        val target = position.coerceIn(0, itemCount - 1)
        list.scrollToPosition(target)
        list.post {
            if (!isOpen) return@post
            list.findViewHolderForAdapterPosition(target)?.itemView?.requestFocus()
        }
    }

    fun back(): Boolean {
        if (!isOpen) return false
        if (popPage()) return true
        close(restore = true)
        return true
    }

    fun close(restore: Boolean = false) {
        if (side == null && visibility == GONE) return
        val cb = if (restore) restoreCallback else null
        restoreCallback = null
        side = null
        stack.clear()
        channels = emptyList()
        currentEntries = emptyList()
        onPickChannel = null
        visibility = GONE
        if (cb != null) cb.invoke() else onClosed()
    }

    fun itemLabel(index: Int): String? = when (side) {
        Side.LEFT -> channels.getOrNull(index)?.let { if (demoChannels) it.title else "${sites[it.site]}　${it.name}" }
        Side.RIGHT -> currentEntries.getOrNull(index)?.label
        null -> null
    }

    fun focusedItemLabel(): String? = when (side) {
        Side.LEFT -> itemLabel(focusedChannelIndex)
        Side.RIGHT -> stack.lastOrNull()?.focusedIndex?.let(::itemLabel)
        null -> null
    }

    fun moveFocusTo(prefix: String): Int {
        val idx = (0 until itemCount).firstOrNull { itemLabel(it)?.startsWith(prefix) == true } ?: return -1
        focusPosition(idx)
        return idx
    }

    fun clickItem(index: Int): Boolean {
        if (!isOpen || index !in 0 until itemCount) return false
        when (side) {
            Side.LEFT -> {
                val room = channels[index]
                val pick = onPickChannel
                close(restore = false)
                pick?.invoke(room)
            }
            Side.RIGHT -> currentEntries[index].onClick()
            null -> return false
        }
        return true
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (!isOpen) return false
        if (event.keyCode == KeyEvent.KEYCODE_BACK) {
            if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
                event.startTracking()
            } else if (event.action == KeyEvent.ACTION_UP && !event.isCanceled) {
                back()
            }
            return true
        }
        if (event.action == KeyEvent.ACTION_DOWN) {
            when (event.keyCode) {
                KeyEvent.KEYCODE_DPAD_RIGHT -> if (side == Side.LEFT) {
                    close(restore = true)
                    return true
                }
                KeyEvent.KEYCODE_DPAD_LEFT -> if (side == Side.RIGHT) {
                    if (!popPage()) close(restore = true)
                    return true
                }
            }
        }
        return super.dispatchKeyEvent(event)
    }

    private inner class Holder(view: View) : RecyclerView.ViewHolder(view)

    private inner class ChannelAdapter : RecyclerView.Adapter<Holder>() {
        override fun getItemCount() = channels.size

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): Holder {
            val row = host.row().apply {
                isFocusable = true
                minimumHeight = host.dp(62)
                setPadding(host.dp(12), host.dp(10), host.dp(12), host.dp(10))
                layoutParams = RecyclerView.LayoutParams(FILL, WRAP).apply { bottomMargin = host.dp(6) }
                addView(View(host).apply { tag = "stripe" }, LinearLayout.LayoutParams(host.dp(3), host.dp(36)).apply {
                    marginEnd = host.dp(10)
                })
                addView(ImageView(host).apply {
                    tag = "icon"
                    scaleType = ImageView.ScaleType.FIT_CENTER
                }, LinearLayout.LayoutParams(host.dp(24), host.dp(24)).apply {
                    marginEnd = host.dp(10)
                })
                addView(host.column().apply {
                    addView(host.label("", 15, Color.WHITE, bold = true).apply { tag = "name" }, FILL, WRAP)
                    gap(3)
                    addView(host.label("", 12, secondary).apply {
                        tag = "title"
                        isSingleLine = true
                        ellipsize = TextUtils.TruncateAt.END
                    }, FILL, WRAP)
                }, LinearLayout.LayoutParams(0, WRAP, 1f))
                addView(host.label("", 11, sky, bold = true).apply {
                    tag = "badge"
                    setPadding(host.dp(8), 0, 0, 0)
                }, WRAP, WRAP)
            }
            return Holder(row)
        }

        override fun onBindViewHolder(holder: Holder, position: Int) {
            val room = channels[position]
            val row = holder.itemView as LinearLayout
            val stripe = row.findViewWithTag<View>("stripe")
            val icon = row.findViewWithTag<ImageView>("icon")
            val nameTv = row.findViewWithTag<TextView>("name")
            val titleTv = row.findViewWithTag<TextView>("title")
            val badgeTv = row.findViewWithTag<TextView>("badge")
            val current = room.key == currentRoomKey

            val displayName = if (demoChannels) room.title else room.name
            nameTv.text = overlayEmoji(displayName, nameTv.paint::hasGlyph)
            val sub = if (demoChannels) "${room.anchor} · ${room.site}" else room.title.ifBlank { sites[room.site].orEmpty() }
            titleTv.text = overlayEmoji(sub, titleTv.paint::hasGlyph)
            icon.setImageDrawable(host.siteIconDrawable(room.site, 22))
            badgeTv.text = when {
                current -> "当前"
                room.online >= 10000 -> "%.1f万".format(room.online / 10000.0)
                room.online > 0 -> "${room.online}"
                room.live -> "直播中"
                else -> ""
            }
            stripe.visibility = if (current) VISIBLE else INVISIBLE

            fun apply(focused: Boolean) {
                row.background = when {
                    focused -> host.box(Color.WHITE, 10)
                    current -> host.box(0xff173754.toInt(), 10, sky, 1)
                    else -> host.box(0xc415263d.toInt(), 10)
                }
                stripe.setBackgroundColor(if (focused) 0xff0f658d.toInt() else sky)
                nameTv.setTextColor(if (focused) ink else Color.WHITE)
                titleTv.setTextColor(if (focused) 0xff3b526e.toInt() else secondary)
                badgeTv.setTextColor(if (focused) 0xff0f658d.toInt() else sky)
            }
            apply(row.isFocused)
            row.setOnFocusChangeListener { _, active ->
                if (active) focusedChannelIndex = holder.bindingAdapterPosition.coerceAtLeast(0)
                apply(active)
            }
            row.setOnClickListener {
                val pick = onPickChannel
                close(restore = false)
                pick?.invoke(room)
            }
        }
    }

    private inner class EntryAdapter : RecyclerView.Adapter<Holder>() {
        init {
            setHasStableIds(true)
        }

        override fun getItemId(position: Int): Long = position.toLong()
        override fun getItemCount() = currentEntries.size

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): Holder {
            val row = host.row().apply {
                isFocusable = true
                minimumHeight = host.dp(48)
                setPadding(host.dp(14), host.dp(10), host.dp(14), host.dp(10))
                layoutParams = RecyclerView.LayoutParams(FILL, WRAP).apply { bottomMargin = host.dp(6) }
                addView(host.column().apply {
                    addView(host.label("", 15, Color.WHITE, bold = true).apply {
                        tag = "title"
                        isSingleLine = false
                        maxLines = 2
                    }, FILL, WRAP)
                    addView(host.label("", 12, secondary).apply {
                        tag = "subtitle"
                        isSingleLine = false
                        maxLines = 2
                        setPadding(0, host.dp(2), 0, 0)
                    }, FILL, WRAP)
                }, LinearLayout.LayoutParams(0, WRAP, 1f))
                addView(host.switchPill(false).apply { tag = "switch" }, WRAP, WRAP)
                addView(host.label("", 14, sky, bold = true).apply {
                    tag = "value"
                    setPadding(host.dp(8), 0, 0, 0)
                }, WRAP, WRAP)
                addView(host.label("", 16, secondary, bold = true).apply {
                    tag = "trail"
                    setPadding(host.dp(6), 0, 0, 0)
                }, WRAP, WRAP)
            }
            return Holder(row)
        }

        override fun onBindViewHolder(holder: Holder, position: Int) {
            val item = currentEntries[position]
            val row = holder.itemView as LinearLayout
            val titleTv = row.findViewWithTag<TextView>("title")
            val subTv = row.findViewWithTag<TextView>("subtitle")
            val switchTv = row.findViewWithTag<TextView>("switch")
            val valueTv = row.findViewWithTag<TextView>("value")
            val trailTv = row.findViewWithTag<TextView>("trail")

            titleTv.text = item.title
            if (!item.subtitle.isNullOrBlank()) {
                subTv.visibility = VISIBLE
                subTv.text = item.subtitle
            } else {
                subTv.visibility = GONE
            }
            if (item.isSwitch) {
                switchTv.visibility = VISIBLE
                valueTv.visibility = GONE
                trailTv.visibility = GONE
            } else {
                switchTv.visibility = GONE
                if (!item.value.isNullOrBlank()) {
                    valueTv.visibility = VISIBLE
                    valueTv.text = item.value
                } else {
                    valueTv.visibility = GONE
                }
                val trail = when {
                    item.selected -> "✓"
                    item.hasSubmenu -> "›"
                    else -> ""
                }
                trailTv.text = trail
                trailTv.visibility = if (trail.isEmpty()) GONE else VISIBLE
            }
            row.contentDescription = item.label

            fun apply(focused: Boolean) {
                row.background = when {
                    focused -> host.box(Color.WHITE, 10)
                    item.selected -> host.box(0xff173754.toInt(), 10, sky, 1)
                    else -> host.box(0xc4162740.toInt(), 10)
                }
                titleTv.setTextColor(if (focused) ink else Color.WHITE)
                subTv.setTextColor(if (focused) 0xff3b526e.toInt() else secondary)
                valueTv.setTextColor(if (focused) 0xff0e5a80.toInt() else sky)
                trailTv.setTextColor(
                    when {
                        focused -> 0xff0e5a80.toInt()
                        item.selected -> sky
                        else -> secondary
                    }
                )
                if (item.isSwitch) updateSwitchPill(switchTv, item.checked, focused)
            }
            apply(row.isFocused)
            row.setOnFocusChangeListener { _, active ->
                if (active) {
                    val idx = holder.bindingAdapterPosition
                    if (idx >= 0) stack.lastOrNull()?.focusedIndex = idx
                }
                apply(active)
            }
            row.setOnClickListener {
                val idx = holder.bindingAdapterPosition
                if (idx >= 0) {
                    stack.lastOrNull()?.focusedIndex = idx
                    item.onClick()
                }
            }
        }
    }
}
