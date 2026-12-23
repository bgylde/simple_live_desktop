package org.simplelive.tv

import org.simplelive.android.coverUrl
import org.simplelive.danmaku.overlayEmoji

import android.content.Context
import android.graphics.Color
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.LayerDrawable
import android.os.Build
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import androidx.recyclerview.widget.DiffUtil
import androidx.recyclerview.widget.ListAdapter
import androidx.recyclerview.widget.RecyclerView
import coil.load
import coil.dispose
import coil.request.CachePolicy
import uniffi.simple_live_ffi.RoomInfo

/** 目录、窗口和卡片都可见才取图。预取到的卡片先显示站点图标。 */
internal class RoomCover(context: Context) : ImageView(context) {
    private var source: String? = null
    private var fallback: Drawable? = null
    private var site: String? = null
    private var channel: Int? = null
    private var visible = false
    private var requested = false
    private val fetch = Runnable {
        val url = source ?: return@Runnable
        if (!visible || !isAttachedToWindow || !isShown || width <= 0 || height <= 0) return@Runnable
        requested = true
        load(url) {
            size(this@RoomCover.width, this@RoomCover.height)
            placeholder(fallback)
            error(fallback)
            diskCachePolicy(CachePolicy.DISABLED)
        }
    }

    fun bind(value: RoomInfo) {
        // 交换文件也能携带头像，只向已允许的图片域名取缩略图。
        val url = coverUrl(value.cover.ifBlank { value.avatar })
        val number = if (BuildConfig.DEBUG && value.site == "local") value.id.toIntOrNull() else null
        if (source == url && site == value.site && channel == number) return
        source = url
        site = value.site
        channel = number
        fallback = if (number != null) ChannelArtwork(number) else {
            // 真实封面按比例铺满，站点的方形图标保留完整轮廓。
            object : LayerDrawable(arrayOf(context.getDrawable(logo(value.site)))) {
                override fun getIntrinsicWidth() = -1
                override fun getIntrinsicHeight() = -1
            }.apply {
                val edge = context.dp(46)
                setLayerSize(0, edge, edge)
                setLayerGravity(0, Gravity.CENTER)
            }
        }
        refresh()
    }

    fun clear() {
        source = null
        site = null
        channel = null
        fallback = null
        refresh()
    }

    private fun refresh() {
        removeCallbacks(fetch)
        if (requested) {
            dispose()
            requested = false
        }
        setImageDrawable(fallback)
        if (source != null && visible && width > 0 && height > 0) post(fetch)
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (source != null) refresh()
    }

    @android.annotation.TargetApi(24)
    override fun onVisibilityAggregated(isVisible: Boolean) {
        super.onVisibilityAggregated(isVisible)
        updateVisibility(isVisible)
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        updateLegacyVisibility()
    }

    override fun onWindowVisibilityChanged(visibility: Int) {
        super.onWindowVisibilityChanged(visibility)
        updateLegacyVisibility()
    }

    override fun onVisibilityChanged(changedView: View, visibility: Int) {
        super.onVisibilityChanged(changedView, visibility)
        updateLegacyVisibility()
    }

    private fun updateLegacyVisibility() {
        if (Build.VERSION.SDK_INT < 24 && isAttachedToWindow) {
            updateVisibility(isShown && windowVisibility == VISIBLE)
        }
    }

    private fun updateVisibility(isVisible: Boolean) {
        if (visible == isVisible) return
        visible = isVisible
        if (source != null) refresh()
    }

    override fun onDetachedFromWindow() {
        visible = false
        if (source != null) refresh()
        super.onDetachedFromWindow()
    }
}

internal class RoomGrid(
    private val open: (RoomInfo) -> Unit,
    private val options: (RoomInfo) -> Unit,
    private val focus: (RoomInfo) -> Unit
) : ListAdapter<RoomInfo, RoomGrid.Card>(object : DiffUtil.ItemCallback<RoomInfo>() {
    override fun areItemsTheSame(old: RoomInfo, new: RoomInfo) = old.key == new.key
    override fun areContentsTheSame(old: RoomInfo, new: RoomInfo) = old == new
}) {
    private val ids = mutableMapOf<String, Long>()
    private var nextId = 0L

    init {
        setHasStableIds(true)
    }

    override fun getItemId(position: Int): Long =
        ids.getOrPut(getItem(position).key) { nextId++ }

    override fun onCurrentListChanged(previousList: List<RoomInfo>, currentList: List<RoomInfo>) {
        ids.keys.retainAll(currentList.mapTo(HashSet()) { it.key })
    }

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int) = Card(parent.context)
    override fun onBindViewHolder(holder: Card, position: Int) = holder.bind(getItem(position))
    override fun onViewRecycled(holder: Card) {
        holder.picture.clear()
    }

    inner class Card(private val ctx: Context) : RecyclerView.ViewHolder(ctx.column()) {
        val picture = RoomCover(ctx)
        val badge = ctx.label("", 11, bold = true)
        val count = ctx.label("", 12, bold = true)
        val title = ctx.label("", 15, bold = true)
        val author = ctx.label("", 13, secondary)
        val icon = ImageView(ctx)
        // 旧电视的精简字库可能缺少实心圆，直播标识单独绘制。
        private val liveDot = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(Color.WHITE)
            setSize(ctx.dp(6), ctx.dp(6))
        }
        private val iconBacking = ctx.box(Color.WHITE, 4)
        private lateinit var room: RoomInfo

        private val width = (ctx.resources.displayMetrics.widthPixels - ctx.dp(52)) / 4 - ctx.dp(16)
        private val height = width * 9 / 16

        init {
            with(ctx) {
                val base = itemView as LinearLayout
                base.layoutParams = RecyclerView.LayoutParams(FILL, WRAP).apply {
                    setMargins(dp(5), dp(5), dp(5), dp(5))
                }
                base.setPadding(dp(3), dp(3), dp(3), dp(7))
                base.background = box(0xff152237.toInt())
                base.isFocusable = true
                base.setOnClickListener { open(room) }
                base.setOnLongClickListener { options(room); true }
                base.setOnFocusChangeListener { v, active ->
                    if (active) focus(room)
                    v.background = if (active) box(Color.WHITE) else box(0xff152237.toInt())
                    title.setTextColor(if (active) ink else Color.WHITE)
                    author.setTextColor(if (active) 0xff374964.toInt() else secondary)
                    v.animate().scaleX(if (active) 1.032f else 1f)
                        .scaleY(if (active) 1.032f else 1f).setDuration(120).start()
                }
                val hero = FrameLayout(ctx).apply {
                    background = box(0xff213554.toInt(), 8)
                    clipToOutline = true
                }
                picture.scaleType = ImageView.ScaleType.CENTER_CROP
                hero.addView(picture, FILL, FILL)
                hero.addView(View(ctx).apply {
                    background = GradientDrawable(GradientDrawable.Orientation.BOTTOM_TOP,
                        intArrayOf(0xab000000.toInt(), Color.TRANSPARENT))
                }, FrameLayout.LayoutParams(FILL, dp(38), Gravity.BOTTOM))
                badge.setPadding(dp(6), dp(2), dp(6), dp(2))
                badge.compoundDrawablePadding = dp(4)
                hero.addView(badge, FrameLayout.LayoutParams(WRAP, WRAP, Gravity.TOP or Gravity.START)
                    .apply { setMargins(dp(7), dp(7), 0, 0) })
                hero.addView(count, FrameLayout.LayoutParams(WRAP, WRAP, Gravity.END or Gravity.BOTTOM)
                    .apply { setMargins(0, 0, dp(8), dp(6)) })
                base.addView(hero, FILL, this@Card.height)
                title.setPadding(dp(7), dp(3), dp(7), 0)
                base.addView(title, FILL, dp(28))
                base.addView(row().apply {
                    gap(7)
                    addView(icon, dp(17), dp(17))
                    gap(5)
                    addView(author, LinearLayout.LayoutParams(0, FILL, 1f))
                    gap(6)
                }, FILL, dp(21))
            }
        }

        fun bind(value: RoomInfo) {
            room = value
            title.text = overlayEmoji(value.title.ifBlank { value.name }, title.paint::hasGlyph)
            author.text = overlayEmoji(value.name, author.paint::hasGlyph)
            icon.setImageResource(logo(value.site))
            icon.contentDescription = sites[value.site]
            // 透明蓝色线稿在深色卡片上容易与底色混在一起。
            icon.background = if (value.site == "bilibili") iconBacking else null
            picture.bind(value)
            val demo = BuildConfig.DEBUG && value.site == "local"
            val live = value.live && !demo
            badge.text = when {
                demo -> "演示"
                live -> "直播中"
                else -> sites[value.site]
            }
            badge.setCompoundDrawablesRelativeWithIntrinsicBounds(if (live) liveDot else null, null, null, null)
            badge.background = ctx.box(if (live) 0xffe43d62.toInt() else 0xbb07121f.toInt(), 5)
            count.text = when {
                value.online >= 10000 -> "%.1f 万人气".format(value.online / 10000.0)
                value.online > 0 -> "${value.online} 人气"
                else -> ""
            }
        }
    }
}
