package org.simplelive.tv

import android.app.Activity
import android.app.AlertDialog
import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.widget.*
import org.simplelive.android.notice
import uniffi.simple_live_ffi.RoomInfo

internal const val FILL = ViewGroup.LayoutParams.MATCH_PARENT
internal const val WRAP = ViewGroup.LayoutParams.WRAP_CONTENT
internal val ink = 0xff0a1321.toInt()
internal val secondary = 0xffa7b9d2.toInt()
internal val sky = 0xff67d5ff.toInt()
internal val sites = linkedMapOf(
    "bilibili" to "哔哩哔哩", "douyu" to "斗鱼", "huya" to "虎牙", "douyin" to "抖音"
)

internal fun logo(site: String) = when (site) {
    "huya" -> R.drawable.huya
    "bilibili" -> R.drawable.bilibili
    "douyu" -> R.drawable.douyu
    "douyin" -> R.drawable.douyin
    else -> R.drawable.logo
}

internal val RoomInfo.key get() = "$site:$id"
internal val RoomInfo.name get() = anchor.ifBlank { "${sites[site]} · $id" }

internal fun Context.dp(value: Int) = (resources.displayMetrics.density * value + .5f).toInt()
internal fun Context.box(color: Int, radius: Int = 10, border: Int = 0) = GradientDrawable().apply {
    cornerRadius = dp(radius).toFloat()
    setColor(color)
    if (border != 0) setStroke(dp(2), border)
}

internal fun Context.label(value: String, size: Int = 15, tint: Int = Color.WHITE, bold: Boolean = false) =
    TextView(this).apply {
        text = value
        textSize = size.toFloat()
        setTextColor(tint)
        if (bold) typeface = Typeface.DEFAULT_BOLD
        gravity = Gravity.CENTER_VERTICAL
        isSingleLine = true
        ellipsize = TextUtils.TruncateAt.END
        includeFontPadding = false
    }

internal fun Context.row() = LinearLayout(this).apply { gravity = Gravity.CENTER_VERTICAL }
internal fun Context.column() = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
internal fun LinearLayout.spacer() = addView(View(context), LinearLayout.LayoutParams(0, 1, 1f))
internal fun LinearLayout.gap(n: Int) = addView(View(context), context.dp(n), context.dp(n))

internal fun Context.action(title: String, compact: Boolean = false, click: () -> Unit) =
    label(title, if (compact) 14 else 16, bold = true).apply {
        gravity = Gravity.CENTER
        isFocusable = true
        minHeight = dp(if (compact) 34 else 40)
        setPadding(dp(13), 0, dp(13), 0)
        background = StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_focused), box(Color.WHITE, 9))
            addState(intArrayOf(android.R.attr.state_selected), box(0xff1c4866.toInt(), 9))
            addState(intArrayOf(), box(if (compact) 0xff1a2b41.toInt() else Color.TRANSPARENT, 9))
        }
        setTextColor(android.content.res.ColorStateList(
            arrayOf(intArrayOf(android.R.attr.state_focused), intArrayOf(android.R.attr.state_selected), intArrayOf()),
            intArrayOf(ink, sky, if (compact) Color.WHITE else secondary)
        ))
        setOnClickListener { click() }
    }

internal fun Context.iconAction(title: String, icon: Int, click: () -> Unit) =
    ImageButton(this).apply {
        contentDescription = title
        isFocusable = true
        setImageResource(icon)
        setPadding(dp(8), dp(8), dp(8), dp(8))
        scaleType = ImageView.ScaleType.FIT_CENTER
        imageTintList = android.content.res.ColorStateList(
            arrayOf(intArrayOf(android.R.attr.state_focused), intArrayOf(android.R.attr.state_selected), intArrayOf()),
            intArrayOf(ink, sky, Color.WHITE)
        )
        background = StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_focused), box(Color.WHITE, 20))
            addState(intArrayOf(android.R.attr.state_selected), box(0xff1c4866.toInt(), 20))
            addState(intArrayOf(), box(0xff1a2b41.toInt(), 20))
        }
        setOnClickListener { click() }
    }

internal fun Activity.pick(title: String, items: List<String>, selected: Int = -1, choose: (Int) -> Unit) =
    TvDialogs(this).pick(title, items, selected, choose)

/** 播放器在定时退出时需要一起关闭独立的窗口，包括延迟读完屏蔽词后才创建的窗口。 */
internal class TvDialogs(private val host: Activity) {
    private var active: AlertDialog? = null
    val visibleDialog get() = active?.takeIf { it.isShowing }
    private var closed = false
    private var restore: (() -> Unit)? = null
    private var generation = 0L

    /** 读取屏蔽词期间若打开过其他窗口，迟到的结果不能抢回焦点。 */
    fun pending(): () -> Boolean {
        val expected = generation
        return { !closed && generation == expected }
    }

    fun restoreOnCancel(callback: () -> Unit) {
        if (active?.isShowing == true) restore = callback
    }

    fun show(builder: AlertDialog.Builder, onDismiss: () -> Unit = {}) {
        if (closed || host.isFinishing || host.isDestroyed) {
            onDismiss()
            return
        }
        generation++
        restore = null
        active?.dismiss()
        active = builder.setOnKeyListener { dialog, key, event ->
            if (key != KeyEvent.KEYCODE_MENU) false else {
                if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) dialog.cancel()
                true
            }
        }.setOnCancelListener {
            if (!closed && active === it) {
                // 恢复操作可能立即打开上一级窗口。旧窗口的异步 dismiss 不能接管新窗口。
                val once = restore
                restore = null
                once?.invoke()
            }
        }.setOnDismissListener {
            if (active === it) {
                active = null
                restore = null
            }
            onDismiss()
        }.show()
    }

    fun pick(title: String, items: List<String>, selected: Int = -1, choose: (Int) -> Unit) =
        pick(title, items, selected, onDismiss = {}, choose = choose)

    fun pick(
        title: String,
        items: List<String>,
        selected: Int = -1,
        onDismiss: () -> Unit,
        choose: (Int) -> Unit,
    ) {
        if (closed) {
            onDismiss()
            return
        }
        if (items.isEmpty()) {
            onDismiss()
            return host.notice("暂时没有可选项")
        }
        val builder = AlertDialog.Builder(host).setTitle(title)
            .setNegativeButton("返回") { dialog, _ -> dialog.cancel() }
        val click = android.content.DialogInterface.OnClickListener { dialog, index ->
            if (!closed) choose(index)
            dialog.dismiss()
        }
        // “进入房间”等操作没有持久选中值，读屏也不应将它们报为单选项。
        if (selected in items.indices) builder.setSingleChoiceItems(items.toTypedArray(), selected, click)
        else builder.setItems(items.toTypedArray(), click)
        show(builder, onDismiss)
        active?.listView?.selector = StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_pressed), host.box(0xff185b7b.toInt(), 6, Color.WHITE))
            addState(intArrayOf(android.R.attr.state_focused), host.box(0xff144365.toInt(), 6, sky))
            addState(intArrayOf(), host.box(Color.TRANSPARENT, 6))
        }
    }

    fun dismiss() {
        restore = null
        active?.dismiss()
        active = null
    }

    fun close() {
        closed = true
        dismiss()
    }
}
