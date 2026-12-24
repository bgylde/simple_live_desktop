package org.simplelive.tv

import android.app.Activity
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.LayerDrawable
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
internal val panelBg = 0xff0f1e33.toInt()
internal val panelSurface = 0xff162740.toInt()
internal val panelBorder = 0xff284366.toInt()
internal val drawerBg = 0xeb0b1729.toInt()
internal val dangerTint = 0xffff6b7a.toInt()
internal val warnTint = 0xffffc857.toInt()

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
internal fun Context.box(color: Int, radius: Int = 10, border: Int = 0, strokeDp: Int = 2) = GradientDrawable().apply {
    cornerRadius = dp(radius).toFloat()
    setColor(color)
    if (border != 0) setStroke(dp(strokeDp), border)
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

internal fun Context.siteIconDrawable(site: String, sizeDp: Int = 20): android.graphics.drawable.Drawable {
    val image = getDrawable(logo(site))!!.mutate()
    val icon = if (site == "bilibili") LayerDrawable(
        arrayOf(box(Color.WHITE, 5), image)
    ) else image
    icon.setBounds(0, 0, dp(sizeDp), dp(sizeDp))
    return icon
}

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
        setTextColor(ColorStateList(
            arrayOf(intArrayOf(android.R.attr.state_focused), intArrayOf(android.R.attr.state_selected), intArrayOf()),
            intArrayOf(ink, sky, if (compact) Color.WHITE else secondary)
        ))
        setOnClickListener { click() }
    }

internal fun Context.modalButton(
    title: String,
    primary: Boolean = false,
    danger: Boolean = false,
    click: () -> Unit,
) = label(title, 15, bold = true).apply {
    gravity = Gravity.CENTER
    isFocusable = true
    minHeight = dp(42)
    minWidth = dp(92)
    setPadding(dp(18), dp(8), dp(18), dp(8))
    val normalBg = when {
        danger -> 0xff46202a.toInt()
        primary -> 0xff1c4f73.toInt()
        else -> 0xff1b2e47.toInt()
    }
    val normalStroke = when {
        danger -> dangerTint
        primary -> sky
        else -> panelBorder
    }
    val normalText = when {
        danger -> dangerTint
        primary -> Color.WHITE
        else -> secondary
    }
    background = StateListDrawable().apply {
        addState(intArrayOf(-android.R.attr.state_enabled), box(0xff132033.toInt(), 9, 0xff22334a.toInt(), 1))
        addState(intArrayOf(android.R.attr.state_focused), box(Color.WHITE, 9))
        addState(intArrayOf(android.R.attr.state_pressed), box(0xffc9eeff.toInt(), 9))
        addState(intArrayOf(), box(normalBg, 9, normalStroke, 1))
    }
    setTextColor(ColorStateList(
        arrayOf(
            intArrayOf(-android.R.attr.state_enabled),
            intArrayOf(android.R.attr.state_focused),
            intArrayOf(android.R.attr.state_pressed),
            intArrayOf(),
        ),
        intArrayOf(0xff5a6f8a.toInt(), ink, ink, normalText),
    ))
    setOnClickListener { click() }
}

/** 非 Checkable 的视觉开关胶囊，兼容遥控器焦点和无单选/复选控件约束。 */
internal fun Context.switchPill(checked: Boolean, focusedParent: Boolean = false) =
    label(if (checked) "开" else "关", 12, bold = true).apply {
        gravity = Gravity.CENTER
        minWidth = dp(46)
        minHeight = dp(24)
        setPadding(dp(10), dp(2), dp(10), dp(2))
        updateSwitchPill(this, checked, focusedParent)
    }

internal fun updateSwitchPill(view: TextView, checked: Boolean, focusedParent: Boolean) {
    val ctx = view.context
    view.text = if (checked) "开" else "关"
    when {
        checked && focusedParent -> {
            view.background = ctx.box(0xff0f658d.toInt(), 12)
            view.setTextColor(Color.WHITE)
        }
        !checked && focusedParent -> {
            view.background = ctx.box(0xffd7e2f0.toInt(), 12)
            view.setTextColor(0xff354962.toInt())
        }
        checked -> {
            view.background = ctx.box(0xff175f83.toInt(), 12, sky, 1)
            view.setTextColor(Color.WHITE)
        }
        else -> {
            view.background = ctx.box(0xff122033.toInt(), 12, panelBorder, 1)
            view.setTextColor(secondary)
        }
    }
}

internal fun Context.styledInput(hintText: String): EditText = EditText(this).apply {
    hint = hintText
    setHintTextColor(0xff7289a8.toInt())
    setTextColor(Color.WHITE)
    textSize = 15f
    setPadding(dp(14), dp(10), dp(14), dp(10))
    minHeight = dp(44)
    background = StateListDrawable().apply {
        addState(intArrayOf(android.R.attr.state_focused), box(0xff142842.toInt(), 10, sky, 2))
        addState(intArrayOf(), box(0xff102035.toInt(), 10, panelBorder, 1))
    }
}

internal fun Context.iconAction(title: String, icon: Int, click: () -> Unit) =
    ImageButton(this).apply {
        contentDescription = title
        isFocusable = true
        setImageResource(icon)
        setPadding(dp(8), dp(8), dp(8), dp(8))
        scaleType = ImageView.ScaleType.FIT_CENTER
        imageTintList = ColorStateList(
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

/** 播放器与主页统一管理 TV 自定义模态窗口，保留取消恢复与异步防抢焦语义。 */
internal class TvDialogs(private val host: Activity) {
    private var active: TvModal? = null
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

    fun show(modal: TvModal, onDismiss: () -> Unit = {}) {
        if (closed || host.isFinishing || host.isDestroyed) {
            onDismiss()
            return
        }
        generation++
        restore = null
        active?.dismiss()
        active = modal
        modal.setOnKeyListener { dialog, key, event ->
            if (key != KeyEvent.KEYCODE_MENU) false else {
                if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) dialog.cancel()
                true
            }
        }
        modal.setOnCancelListener {
            if (!closed && active === it) {
                val once = restore
                restore = null
                once?.invoke()
            }
        }
        modal.setOnDismissListener {
            if (active === it) {
                active = null
                restore = null
            }
            onDismiss()
        }
        modal.show()
    }

    fun pick(
        title: String,
        items: List<String>,
        selected: Int = -1,
        choose: (Int) -> Unit,
    ) = pick(title, items, selected, dockEnd = false, onDismiss = {}, choose = choose)

    fun pick(
        title: String,
        items: List<String>,
        selected: Int = -1,
        dockEnd: Boolean = false,
        subtitle: String? = null,
        iconRes: Int = 0,
        onDismiss: () -> Unit = {},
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
        val choices = items.mapIndexed { index, text ->
            ChoiceItem(title = text, selected = index == selected)
        }
        pickChoices(
            title = title,
            items = choices,
            selectedIndex = selected,
            dockEnd = dockEnd,
            subtitle = subtitle,
            iconRes = iconRes,
            onDismiss = onDismiss,
            choose = choose,
        )
    }

    fun pickChoices(
        title: String,
        items: List<ChoiceItem>,
        selectedIndex: Int = -1,
        dockEnd: Boolean = false,
        subtitle: String? = null,
        iconRes: Int = 0,
        onDismiss: () -> Unit = {},
        choose: (Int) -> Unit,
    ) {
        if (closed) {
            onDismiss()
            return
        }
        if (items.none { !it.isHeader }) {
            onDismiss()
            return host.notice("暂时没有可选项")
        }
        lateinit var modal: TvChoiceModal
        modal = TvChoiceModal(
            host = host,
            title = title,
            items = items,
            initialIndex = selectedIndex,
            dockEnd = dockEnd,
            subtitle = subtitle,
            iconRes = iconRes,
            onSelect = { index ->
                if (!closed) choose(index)
                modal.dismiss()
            },
        )
        show(modal, onDismiss)
    }

    fun confirm(
        title: String,
        message: String,
        positiveText: String,
        negativeText: String = "取消",
        neutralText: String? = null,
        tone: TvConfirmModal.Tone = TvConfirmModal.Tone.NORMAL,
        details: List<Pair<String, String>> = emptyList(),
        secure: Boolean = false,
        onPositive: () -> Unit,
        onNeutral: (() -> Unit)? = null,
        onDismiss: () -> Unit = {},
    ) {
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
            onPositive = onPositive,
            onNeutral = onNeutral,
        )
        show(modal, onDismiss)
    }

    fun busy(
        title: String,
        message: String = "",
        cancellable: Boolean = true,
        secure: Boolean = false,
        onCancel: (() -> Unit)? = null,
        onDismiss: () -> Unit = {},
    ) {
        val modal = TvBusyModal(host, title, message, cancellable, secure, onCancel)
        show(modal, onDismiss)
    }

    fun form(
        title: String,
        fields: List<TvFormModal.FieldSpec>,
        subtitle: String? = null,
        helperNote: String? = null,
        positiveText: String = "确认",
        negativeText: String = "取消",
        secure: Boolean = false,
        onSubmit: (TvFormModal, List<String>) -> Boolean,
        onDismiss: () -> Unit = {},
    ) {
        val modal = TvFormModal(
            host = host,
            title = title,
            fields = fields,
            subtitle = subtitle,
            helperNote = helperNote,
            positiveText = positiveText,
            negativeText = negativeText,
            secure = secure,
            onSubmit = onSubmit,
        )
        show(modal, onDismiss)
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
