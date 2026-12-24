package org.simplelive.tv

import android.app.Activity
import android.app.Dialog
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.os.Build
import android.text.InputFilter
import android.text.InputType
import android.text.TextUtils
import android.text.method.PasswordTransformationMethod
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import org.simplelive.android.QrMatrixView
import uniffi.simple_live_ffi.encodeQr

internal data class ChoiceItem(
    val title: String,
    val subtitle: String? = null,
    val value: String? = null,
    val iconRes: Int = 0,
    val siteIcon: String? = null,
    val selected: Boolean = false,
    val danger: Boolean = false,
    val isHeader: Boolean = false,
)

/** 所有 TV 自定义弹窗的基类：透明全屏遮罩、统一深海蓝视觉与遥控器访问器。 */
internal open class TvModal(
    protected val host: Activity,
    secure: Boolean = false,
) : Dialog(host, R.style.LiveModal) {
    protected val backdrop = FrameLayout(host).apply {
        setBackgroundColor(0x9e050b16.toInt())
    }
    open var positiveButton: TextView? = null
        protected set
    open var negativeButton: TextView? = null
        protected set
    open var neutralButton: TextView? = null
        protected set
    open var titleView: TextView? = null
        protected set
    open val bodyText: String get() = ""
    open val errorText: String? get() = null
    open val choiceCount: Int get() = 0
    open fun choiceLabel(index: Int): String? = null
    open fun focusedChoiceLabel(): String? = null
    open fun focusedChoiceIndex(): Int = -1
    open fun clickChoice(index: Int): Boolean = false
    open fun moveChoiceTo(prefix: String): Int = -1
    open fun fieldCount(): Int = 0
    open fun fieldView(index: Int): EditText? = null
    open fun fieldError(index: Int): String? = null

    init {
        if (secure) window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        setContentView(backdrop, ViewGroup.LayoutParams(FILL, FILL))
        setCanceledOnTouchOutside(true)
        backdrop.setOnClickListener {
            if (isShowing) cancel()
        }
    }

    override fun setCancelable(flag: Boolean) {
        super.setCancelable(flag)
        backdrop.isClickable = flag
        if (!flag) backdrop.setOnClickListener(null)
        else backdrop.setOnClickListener { if (isShowing) cancel() }
    }

    protected fun attachCard(
        card: View,
        widthDp: Int,
        dockEnd: Boolean = false,
        maxHeightFraction: Float = 0.86f,
    ) {
        card.isClickable = true
        val dm = host.resources.displayMetrics
        val targetWidth = minOf(host.dp(widthDp), (dm.widthPixels * if (dockEnd) 0.44f else 0.90f).toInt())
        val params = if (dockEnd) {
            FrameLayout.LayoutParams(targetWidth, FILL, Gravity.END).apply {
                setMargins(0, host.dp(14), host.dp(14), host.dp(14))
            }
        } else {
            val maxH = (dm.heightPixels * maxHeightFraction).toInt()
            card.minimumHeight = 0
            FrameLayout.LayoutParams(targetWidth, WRAP, Gravity.CENTER).apply {
                setMargins(host.dp(24), host.dp(20), host.dp(24), host.dp(20))
            }.also {
                card.tag = maxH
            }
        }
        backdrop.addView(card, params)
        if (!dockEnd) {
            card.addOnLayoutChangeListener { v, _, top, _, bottom, _, _, _, _ ->
                val cap = (v.tag as? Int) ?: return@addOnLayoutChangeListener
                if (bottom - top > cap && v.layoutParams.height != cap) {
                    v.layoutParams = (v.layoutParams as FrameLayout.LayoutParams).apply { height = cap }
                }
            }
        }
    }

    override fun show() {
        super.show()
        window?.setLayout(FILL, FILL)
        window?.setBackgroundDrawableResource(android.R.color.transparent)
    }

    protected fun modalCard(dockEnd: Boolean = false) = host.column().apply {
        background = host.box(if (dockEnd) drawerBg else panelBg, 18, panelBorder, 1)
        elevation = host.dp(18).toFloat()
        setPadding(host.dp(24), host.dp(20), host.dp(24), host.dp(18))
    }

    protected fun headerBar(title: String, subtitle: String? = null, iconRes: Int = 0, siteIcon: String? = null) =
        host.row().apply {
            val hasIcon = iconRes != 0 || siteIcon != null
            if (hasIcon) {
                val iv = ImageView(host).apply {
                    when {
                        siteIcon != null -> setImageDrawable(host.siteIconDrawable(siteIcon, 28))
                        else -> setImageResource(iconRes)
                    }
                    scaleType = ImageView.ScaleType.FIT_CENTER
                }
                addView(iv, host.dp(32), host.dp(32))
                gap(12)
            }
            addView(host.column().apply {
                val tv = host.label(title, 20, Color.WHITE, bold = true).apply {
                    isSingleLine = false
                    maxLines = 2
                }
                titleView = tv
                addView(tv, FILL, WRAP)
                if (!subtitle.isNullOrBlank()) {
                    gap(4)
                    addView(host.label(subtitle, 13, secondary).apply {
                        isSingleLine = false
                        maxLines = 2
                    }, FILL, WRAP)
                }
            }, LinearLayout.LayoutParams(0, WRAP, 1f))
        }

    protected fun hintBar(text: String) = host.label(text, 12, 0xff7f96b5.toInt()).apply {
        gravity = Gravity.CENTER
        setPadding(0, host.dp(10), 0, 0)
    }

    protected fun divider() = View(host).apply {
        setBackgroundColor(0xff1e334f.toInt())
    }
}

/** 列表选择与操作菜单：支持居中弹出或右侧停靠、图标、副标题、选中标记与分组。 */
internal class TvChoiceModal(
    host: Activity,
    title: String,
    private val items: List<ChoiceItem>,
    initialIndex: Int = -1,
    dockEnd: Boolean = false,
    subtitle: String? = null,
    iconRes: Int = 0,
    siteIcon: String? = null,
    hint: String = "确认键选择 · 返回键关闭",
    private val onSelect: (Int) -> Unit,
) : TvModal(host) {
    private val actionRows = mutableListOf<ChoiceItem>()
    private val actionAdapterPositions = mutableListOf<Int>()
    private val list = RecyclerView(host)
    private var focusedAction = -1

    override val choiceCount: Int get() = actionRows.size

    override fun choiceLabel(index: Int): String? = actionRows.getOrNull(index)?.let { item ->
        if (item.value.isNullOrBlank()) item.title else "${item.title}　${item.value}"
    }

    override fun focusedChoiceLabel(): String? = choiceLabel(focusedAction)
    override fun focusedChoiceIndex(): Int = focusedAction

    override fun clickChoice(index: Int): Boolean {
        if (index !in actionRows.indices) return false
        onSelect(index)
        return true
    }

    override fun moveChoiceTo(prefix: String): Int {
        val target = actionRows.indexOfFirst { it.title.startsWith(prefix) || choiceLabel(actionRows.indexOf(it))?.startsWith(prefix) == true }
        if (target < 0) return -1
        val pos = actionAdapterPositions[target]
        list.scrollToPosition(pos)
        list.post {
            list.findViewHolderForAdapterPosition(pos)?.itemView?.requestFocus()
        }
        return target
    }

    init {
        items.forEachIndexed { adapterPos, item ->
            if (!item.isHeader) {
                actionRows.add(item)
                actionAdapterPositions.add(adapterPos)
            }
        }
        val card = modalCard(dockEnd)
        card.addView(headerBar(title, subtitle, iconRes, siteIcon), FILL, WRAP)
        card.gap(12)
        card.addView(divider(), FILL, host.dp(1))
        card.gap(10)
        list.apply {
            layoutManager = LinearLayoutManager(host)
            itemAnimator = null
            overScrollMode = View.OVER_SCROLL_NEVER
            adapter = Adapter()
        }
        card.addView(list, LinearLayout.LayoutParams(FILL, if (dockEnd) 0 else WRAP, 1f))
        if (!dockEnd) {
            card.addView(divider(), FILL, host.dp(1))
        }
        card.addView(hintBar(hint), FILL, WRAP)
        attachCard(card, widthDp = if (dockEnd) 410 else 480, dockEnd = dockEnd)

        val focusTarget = if (initialIndex in actionRows.indices) initialIndex else 0
        if (actionAdapterPositions.isNotEmpty()) {
            val pos = actionAdapterPositions[focusTarget]
            list.post {
                list.scrollToPosition(pos)
                list.post {
                    list.findViewHolderForAdapterPosition(pos)?.itemView?.requestFocus()
                }
            }
        }
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode == KeyEvent.KEYCODE_DPAD_LEFT && actionRows.isNotEmpty()) {
            // Allow docked end choice sheets to close with left key on single-level picks
            if (backdrop.getChildAt(0).layoutParams is FrameLayout.LayoutParams &&
                (backdrop.getChildAt(0).layoutParams as FrameLayout.LayoutParams).gravity == Gravity.END
            ) {
                cancel()
                return true
            }
        }
        return super.onKeyDown(keyCode, event)
    }

    private inner class Holder(view: View) : RecyclerView.ViewHolder(view)

    private inner class Adapter : RecyclerView.Adapter<Holder>() {
        override fun getItemCount() = items.size
        override fun getItemViewType(position: Int) = if (items[position].isHeader) 0 else 1

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): Holder {
            if (viewType == 0) {
                val tv = host.label("", 12, 0xff7f9ab8.toInt(), bold = true).apply {
                    isFocusable = false
                    setPadding(host.dp(12), host.dp(12), host.dp(12), host.dp(4))
                    layoutParams = RecyclerView.LayoutParams(FILL, WRAP)
                }
                return Holder(tv)
            }
            val row = host.row().apply {
                isFocusable = true
                minimumHeight = host.dp(48)
                setPadding(host.dp(14), host.dp(10), host.dp(14), host.dp(10))
                layoutParams = RecyclerView.LayoutParams(FILL, WRAP).apply {
                    bottomMargin = host.dp(6)
                }
                val stripe = View(host).apply { tag = "stripe" }
                addView(stripe, LinearLayout.LayoutParams(host.dp(3), host.dp(22)).apply {
                    marginEnd = host.dp(10)
                })
                val icon = ImageView(host).apply {
                    tag = "icon"
                    scaleType = ImageView.ScaleType.FIT_CENTER
                }
                addView(icon, LinearLayout.LayoutParams(host.dp(24), host.dp(24)).apply {
                    marginEnd = host.dp(10)
                })
                val textCol = host.column().apply {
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
                }
                addView(textCol, LinearLayout.LayoutParams(0, WRAP, 1f))
                val value = host.label("", 14, sky, bold = true).apply {
                    tag = "value"
                    setPadding(host.dp(10), 0, 0, 0)
                }
                addView(value, WRAP, WRAP)
                val check = host.label("✓", 15, sky, bold = true).apply {
                    tag = "check"
                    setPadding(host.dp(8), 0, 0, 0)
                }
                addView(check, WRAP, WRAP)
            }
            return Holder(row)
        }

        override fun onBindViewHolder(holder: Holder, position: Int) {
            val item = items[position]
            if (item.isHeader) {
                (holder.itemView as TextView).text = item.title
                return
            }
            val actionIndex = actionAdapterPositions.indexOf(position)
            val row = holder.itemView as LinearLayout
            val stripe = row.findViewWithTag<View>("stripe")
            val icon = row.findViewWithTag<ImageView>("icon")
            val title = row.findViewWithTag<TextView>("title")
            val subtitle = row.findViewWithTag<TextView>("subtitle")
            val value = row.findViewWithTag<TextView>("value")
            val check = row.findViewWithTag<TextView>("check")

            title.text = item.title
            if (!item.subtitle.isNullOrBlank()) {
                subtitle.visibility = View.VISIBLE
                subtitle.text = item.subtitle
            } else {
                subtitle.visibility = View.GONE
            }
            if (item.siteIcon != null) {
                icon.visibility = View.VISIBLE
                icon.setImageDrawable(host.siteIconDrawable(item.siteIcon, 22))
            } else if (item.iconRes != 0) {
                icon.visibility = View.VISIBLE
                icon.setImageResource(item.iconRes)
            } else {
                icon.visibility = View.GONE
            }
            if (!item.value.isNullOrBlank()) {
                value.visibility = View.VISIBLE
                value.text = item.value
            } else {
                value.visibility = View.GONE
            }
            check.visibility = if (item.selected) View.VISIBLE else View.GONE
            stripe.visibility = if (item.selected) View.VISIBLE else View.INVISIBLE

            fun applyColors(focused: Boolean) {
                row.background = when {
                    focused -> host.box(Color.WHITE, 10)
                    item.danger -> host.box(0xff2e1924.toInt(), 10, 0xff6e2d3b.toInt(), 1)
                    item.selected -> host.box(0xff173754.toInt(), 10, sky, 1)
                    else -> host.box(panelSurface, 10)
                }
                stripe.setBackgroundColor(if (focused) 0xff0f658d.toInt() else sky)
                title.setTextColor(
                    when {
                        focused && item.danger -> 0xffa61d34.toInt()
                        focused -> ink
                        item.danger -> dangerTint
                        else -> Color.WHITE
                    }
                )
                subtitle.setTextColor(if (focused) 0xff3b526e.toInt() else secondary)
                value.setTextColor(if (focused) 0xff0e5a80.toInt() else sky)
                check.setTextColor(if (focused) 0xff0e5a80.toInt() else sky)
            }
            applyColors(row.isFocused)
            row.setOnFocusChangeListener { _, active ->
                if (active) focusedAction = actionIndex
                applyColors(active)
            }
            row.setOnClickListener {
                if (actionIndex >= 0) onSelect(actionIndex)
            }
        }
    }
}

/** 警示与二次确认弹窗：支持徽章色调、结构化键值详情卡、滚动正文与默认聚焦取消按钮。 */
internal class TvConfirmModal(
    host: Activity,
    title: String,
    private val message: String,
    positiveText: String? = null,
    negativeText: String = "取消",
    neutralText: String? = null,
    tone: Tone = Tone.NORMAL,
    details: List<Pair<String, String>> = emptyList(),
    secure: Boolean = false,
    private val autoDismissOnPositive: Boolean = true,
    private val autoDismissOnNeutral: Boolean = true,
    private val onPositive: (() -> Unit)? = null,
    private val onNeutral: (() -> Unit)? = null,
    private val onNegative: (() -> Unit)? = null,
) : TvModal(host, secure) {
    enum class Tone { NORMAL, WARNING, DANGER }

    override val bodyText: String get() = message

    init {
        val accent = when (tone) {
            Tone.NORMAL -> sky
            Tone.WARNING -> warnTint
            Tone.DANGER -> dangerTint
        }
        val badgeText = when (tone) {
            Tone.NORMAL -> null
            Tone.WARNING -> "注意"
            Tone.DANGER -> "风险操作"
        }
        val card = modalCard().apply {
            background = host.box(panelBg, 18, if (tone == Tone.NORMAL) panelBorder else accent, 1)
        }
        if (badgeText != null) {
            val badge = host.label(badgeText, 12, ink, bold = true).apply {
                background = host.box(accent, 6)
                setPadding(host.dp(8), host.dp(3), host.dp(8), host.dp(3))
            }
            card.addView(badge, WRAP, WRAP)
            card.gap(10)
        }
        card.addView(headerBar(title), FILL, WRAP)
        card.gap(12)
        if (details.isNotEmpty()) {
            val detailBox = host.column().apply {
                background = host.box(panelSurface, 12, panelBorder, 1)
                setPadding(host.dp(14), host.dp(10), host.dp(14), host.dp(10))
                details.forEachIndexed { i, (k, v) ->
                    if (i > 0) gap(6)
                    addView(host.row().apply {
                        addView(host.label(k, 13, secondary, bold = true), host.dp(82), WRAP)
                        gap(10)
                        addView(host.label(v, 14, Color.WHITE).apply {
                            isSingleLine = false
                            maxLines = 3
                        }, LinearLayout.LayoutParams(0, WRAP, 1f))
                    }, FILL, WRAP)
                }
            }
            card.addView(detailBox, FILL, WRAP)
            card.gap(12)
        }
        val bodyScroll = ScrollView(host).apply {
            isFocusable = false
            addView(host.label(message, 15, 0xffd7e4f5.toInt()).apply {
                isSingleLine = false
                setLineSpacing(host.dp(4).toFloat(), 1f)
            }, FILL, WRAP)
        }
        card.addView(bodyScroll, LinearLayout.LayoutParams(FILL, WRAP, 1f))
        card.gap(18)

        val buttons = host.row().apply { gravity = Gravity.END }
        val neg = host.modalButton(negativeText) {
            onNegative?.invoke()
            cancel()
        }
        negativeButton = neg
        buttons.addView(neg)
        if (neutralText != null) {
            buttons.gap(10)
            val neu = host.modalButton(neutralText) {
                onNeutral?.invoke()
                if (autoDismissOnNeutral && isShowing) dismiss()
            }
            neutralButton = neu
            buttons.addView(neu)
        }
        if (positiveText != null) {
            buttons.gap(10)
            val pos = host.modalButton(
                positiveText,
                primary = tone != Tone.DANGER,
                danger = tone == Tone.DANGER,
            ) {
                onPositive?.invoke()
                if (autoDismissOnPositive && isShowing) dismiss()
            }
            positiveButton = pos
            buttons.addView(pos)
        }
        card.addView(buttons, FILL, WRAP)
        attachCard(card, widthDp = 540)
        neg.post { neg.requestFocus() }
    }
}

/** 带旋转进度条的 TV 异步加载框。 */
internal class TvBusyModal(
    host: Activity,
    title: String,
    private val message: String = "",
    cancellable: Boolean = true,
    secure: Boolean = false,
    private val onCancelClick: (() -> Unit)? = null,
) : TvModal(host, secure) {
    override val bodyText: String get() = message

    init {
        setCancelable(cancellable)
        val card = modalCard()
        card.addView(host.row().apply {
            val spinner = ProgressBar(host).apply {
                indeterminateTintList = ColorStateList.valueOf(sky)
            }
            addView(spinner, host.dp(34), host.dp(34))
            gap(16)
            addView(host.column().apply {
                val tv = host.label(title, 18, Color.WHITE, bold = true).apply {
                    isSingleLine = false
                    maxLines = 2
                }
                titleView = tv
                addView(tv, FILL, WRAP)
                if (message.isNotBlank()) {
                    gap(5)
                    addView(host.label(message, 14, secondary).apply {
                        isSingleLine = false
                        maxLines = 3
                    }, FILL, WRAP)
                }
            }, LinearLayout.LayoutParams(0, WRAP, 1f))
        }, FILL, WRAP)
        if (cancellable) {
            card.gap(16)
            val cancelBtn = host.modalButton("取消") {
                onCancelClick?.invoke()
                cancel()
            }
            negativeButton = cancelBtn
            card.addView(host.row().apply {
                gravity = Gravity.END
                addView(cancelBtn)
            }, FILL, WRAP)
            cancelBtn.post { cancelBtn.requestFocus() }
        }
        attachCard(card, widthDp = 440)
    }
}

/** TV 自定义表单弹窗：深色圆角输入框、内联错误条、遥控器键盘策略与密码安全清零。 */
internal class TvFormModal(
    host: Activity,
    title: String,
    fields: List<FieldSpec>,
    subtitle: String? = null,
    helperNote: String? = null,
    positiveText: String = "确认",
    negativeText: String = "取消",
    secure: Boolean = false,
    private val onSubmit: (TvFormModal, List<String>) -> Boolean,
) : TvModal(host, secure) {
    data class FieldSpec(
        val label: String,
        val hint: String,
        val initial: String = "",
        val inputType: Int = InputType.TYPE_CLASS_TEXT,
        val password: Boolean = false,
        val maxLength: Int = 4096,
        val privateField: Boolean = password,
        val imeAction: Int = EditorInfo.IME_ACTION_NEXT,
    )

    private val editors = mutableListOf<EditText>()
    private val errorViews = mutableListOf<TextView>()
    private val fieldErrors = mutableListOf<String?>()
    private val globalError: TextView

    override val errorText: String?
        get() = fieldErrors.firstOrNull { !it.isNullOrBlank() } ?: globalError.text?.toString()?.takeIf { it.isNotBlank() }

    override fun fieldCount() = editors.size
    override fun fieldView(index: Int) = editors.getOrNull(index)
    override fun fieldError(index: Int) = fieldErrors.getOrNull(index)

    fun setFieldError(index: Int, message: String?) {
        if (index !in editors.indices) return
        fieldErrors[index] = message
        val errView = errorViews[index]
        if (message.isNullOrBlank()) {
            errView.text = ""
            errView.visibility = View.GONE
        } else {
            errView.text = message
            errView.visibility = View.VISIBLE
            editors[index].requestFocus()
        }
    }

    fun setGlobalError(message: String?) {
        if (message.isNullOrBlank()) {
            globalError.text = ""
            globalError.visibility = View.GONE
        } else {
            globalError.text = message
            globalError.visibility = View.VISIBLE
        }
    }

    fun clearErrors() {
        for (i in editors.indices) {
            fieldErrors[i] = null
            errorViews[i].text = ""
            errorViews[i].visibility = View.GONE
        }
        setGlobalError(null)
    }

    fun clearFields() {
        editors.forEach { it.text?.clear() }
    }

    private fun submit() {
        if (!isShowing) return
        clearErrors()
        val values = editors.map { it.text?.toString().orEmpty() }
        if (onSubmit(this, values)) {
            clearFields()
            dismiss()
        }
    }

    override fun dismiss() {
        clearFields()
        super.dismiss()
    }

    init {
        val card = modalCard().apply {
            isSaveEnabled = false
            isSaveFromParentEnabled = false
            if (Build.VERSION.SDK_INT >= 26) {
                importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
            }
            if (Build.VERSION.SDK_INT >= 30) {
                importantForContentCapture = View.IMPORTANT_FOR_CONTENT_CAPTURE_NO_EXCLUDE_DESCENDANTS
            }
        }
        card.addView(headerBar(title, subtitle), FILL, WRAP)
        card.gap(12)
        val formBody = host.column().apply {
            isSaveEnabled = false
            isSaveFromParentEnabled = false
            if (Build.VERSION.SDK_INT >= 26) {
                importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
            }
            if (Build.VERSION.SDK_INT >= 30) {
                importantForContentCapture = View.IMPORTANT_FOR_CONTENT_CAPTURE_NO_EXCLUDE_DESCENDANTS
            }
        }
        fields.forEachIndexed { index, spec ->
            if (index > 0) formBody.gap(10)
            val wrapper = host.column().apply {
                isSaveEnabled = false
                isSaveFromParentEnabled = false
                if (Build.VERSION.SDK_INT >= 26) {
                    importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
                }
                if (Build.VERSION.SDK_INT >= 30) {
                    importantForContentCapture = View.IMPORTANT_FOR_CONTENT_CAPTURE_NO_EXCLUDE_DESCENDANTS
                }
            }
            wrapper.addView(host.label(spec.label, 13, secondary, bold = true), FILL, WRAP)
            wrapper.gap(5)
            val edit = host.styledInput(spec.hint).apply {
                id = View.generateViewId()
                isSingleLine = true
                inputType = spec.inputType or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or
                    (if (spec.password) InputType.TYPE_TEXT_VARIATION_PASSWORD else 0)
                if (spec.password) transformationMethod = PasswordTransformationMethod.getInstance()
                val action = if (index == fields.lastIndex) EditorInfo.IME_ACTION_DONE else spec.imeAction
                imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN or action
                if (Build.VERSION.SDK_INT >= 26) {
                    imeOptions = imeOptions or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
                }
                filters = arrayOf(InputFilter.LengthFilter(spec.maxLength))
                isSaveEnabled = false
                showSoftInputOnFocus = false
                if (spec.initial.isNotEmpty()) setText(spec.initial)
                setOnClickListener {
                    requestFocus()
                    host.getSystemService(InputMethodManager::class.java)?.showSoftInput(this, 0)
                }
                setOnEditorActionListener { _, code, keyEvent ->
                    when {
                        code == EditorInfo.IME_ACTION_DONE || code == EditorInfo.IME_ACTION_SEARCH -> {
                            submit()
                            true
                        }
                        code == EditorInfo.IME_ACTION_NEXT && index < fields.lastIndex -> {
                            editors[index + 1].requestFocus()
                            true
                        }
                        keyEvent?.keyCode == KeyEvent.KEYCODE_ENTER && keyEvent.action == KeyEvent.ACTION_UP -> {
                            if (index < fields.lastIndex) editors[index + 1].requestFocus() else submit()
                            true
                        }
                        else -> false
                    }
                }
            }
            val err = host.label("", 12, dangerTint).apply {
                isSingleLine = false
                setPadding(host.dp(4), host.dp(4), host.dp(4), 0)
                visibility = View.GONE
            }
            editors.add(edit)
            errorViews.add(err)
            fieldErrors.add(null)
            wrapper.addView(edit, FILL, WRAP)
            wrapper.addView(err, FILL, WRAP)
            formBody.addView(wrapper, FILL, WRAP)
        }
        if (!helperNote.isNullOrBlank()) {
            formBody.gap(12)
            formBody.addView(host.label(helperNote, 12, 0xff8ea6c7.toInt()).apply {
                isSingleLine = false
                background = host.box(0xff122338.toInt(), 8)
                setPadding(host.dp(12), host.dp(8), host.dp(12), host.dp(8))
                setLineSpacing(host.dp(2).toFloat(), 1f)
            }, FILL, WRAP)
        }
        globalError = host.label("", 13, dangerTint).apply {
            isSingleLine = false
            setPadding(host.dp(4), host.dp(8), host.dp(4), 0)
            visibility = View.GONE
        }
        formBody.addView(globalError, FILL, WRAP)
        val scroll = ScrollView(host).apply {
            isFocusable = false
            addView(formBody, FILL, WRAP)
        }
        card.addView(scroll, LinearLayout.LayoutParams(FILL, WRAP, 1f))
        card.gap(16)

        val buttons = host.row().apply { gravity = Gravity.END }
        val neg = host.modalButton(negativeText) { cancel() }.apply { id = View.generateViewId() }
        val pos = host.modalButton(positiveText, primary = true) { submit() }.apply { id = View.generateViewId() }
        negativeButton = neg
        positiveButton = pos
        buttons.addView(neg)
        buttons.gap(10)
        buttons.addView(pos)
        card.addView(buttons, FILL, WRAP)

        // Link remote focus chain vertically
        for (i in 0 until editors.lastIndex) {
            editors[i].nextFocusDownId = editors[i + 1].id
            editors[i + 1].nextFocusUpId = editors[i].id
        }
        if (editors.isNotEmpty()) {
            editors.last().nextFocusDownId = pos.id
            pos.nextFocusUpId = editors.last().id
            neg.nextFocusUpId = editors.last().id
        }
        attachCard(card, widthDp = 560)
        editors.firstOrNull()?.post { editors.firstOrNull()?.requestFocus() }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val current = currentFocus
        if (current != null) {
            val imeVisible = ViewCompat.getRootWindowInsets(current)
                ?.isVisible(WindowInsetsCompat.Type.ime()) == true
            if (!imeVisible) {
                when (event.keyCode) {
                    KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN -> {
                        if (event.action == KeyEvent.ACTION_DOWN) {
                            val targetId = if (event.keyCode == KeyEvent.KEYCODE_DPAD_UP) {
                                current.nextFocusUpId
                            } else {
                                current.nextFocusDownId
                            }
                            if (targetId != View.NO_ID) {
                                findViewById<View>(targetId)?.requestFocus()
                                return true
                            }
                        } else if (event.action == KeyEvent.ACTION_UP) {
                            return true
                        }
                    }
                    KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> {
                        if (current is EditText) {
                            if (event.action == KeyEvent.ACTION_UP && !event.isCanceled) {
                                current.performClick()
                            }
                            return true
                        }
                    }
                }
            }
        }
        return super.dispatchKeyEvent(event)
    }
}

/** TV 结构化屏蔽词 / 正则管理弹窗：列表逐条删除 + 底部单行添加 + 清空全部。 */
internal class TvKeywordEditorModal(
    host: Activity,
    title: String,
    initial: List<String>,
    private val regex: Boolean,
    private val onSave: (List<String>, (Boolean, String?) -> Unit) -> Unit,
) : TvModal(host) {
    private val items = initial.toMutableList()
    private val countBadge = host.label("", 12, sky, bold = true)
    private val list = RecyclerView(host)
    private val emptyHint = host.label(if (regex) "暂无正则表达式，在下方添加" else "暂无屏蔽词，在下方添加", 14, secondary).apply {
        gravity = Gravity.CENTER
        setPadding(0, host.dp(24), 0, host.dp(24))
    }
    private val input = host.styledInput(if (regex) "输入正则表达式，例如 ^抽奖" else "输入要屏蔽的关键词").apply {
        id = View.generateViewId()
        isSingleLine = true
        showSoftInputOnFocus = false
        imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        setOnClickListener {
            requestFocus()
            host.getSystemService(InputMethodManager::class.java)?.showSoftInput(this, 0)
        }
        setOnEditorActionListener { _, action, key ->
            if (action == EditorInfo.IME_ACTION_DONE || key?.keyCode == KeyEvent.KEYCODE_ENTER && key.action == KeyEvent.ACTION_UP) {
                addInput()
                true
            } else false
        }
    }
    private val errorView = host.label("", 12, dangerTint).apply {
        isSingleLine = false
        visibility = View.GONE
        setPadding(host.dp(4), host.dp(4), host.dp(4), 0)
    }
    private val adapter = KeywordAdapter()

    override val errorText: String? get() = errorView.text?.toString()?.takeIf { it.isNotBlank() }

    private fun refreshList() {
        countBadge.text = "${items.size} 条"
        emptyHint.visibility = if (items.isEmpty()) View.VISIBLE else View.GONE
        list.visibility = if (items.isEmpty()) View.GONE else View.VISIBLE
        adapter.notifyDataSetChanged()
    }

    private fun addInput() {
        val text = input.text?.toString()?.trim().orEmpty()
        if (text.isEmpty()) return
        if (text in items) {
            errorView.text = "该条目已存在"
            errorView.visibility = View.VISIBLE
            return
        }
        errorView.visibility = View.GONE
        errorView.text = ""
        items.add(text)
        input.setText("")
        refreshList()
    }

    private fun currentValuesForSave(): List<String> {
        val draft = input.text?.toString()?.trim().orEmpty()
        return if (draft.isNotEmpty() && draft !in items) items + draft else items.toList()
    }

    init {
        val card = modalCard()
        card.addView(host.row().apply {
            val tv = host.label(title, 20, Color.WHITE, bold = true)
            titleView = tv
            addView(tv, LinearLayout.LayoutParams(0, WRAP, 1f))
            countBadge.background = host.box(0xff183552.toInt(), 8)
            countBadge.setPadding(host.dp(10), host.dp(4), host.dp(10), host.dp(4))
            addView(countBadge)
        }, FILL, WRAP)
        card.gap(6)
        card.addView(host.label("选中词条按确认键删除；修改后点击「保存」生效。", 13, secondary), FILL, WRAP)
        card.gap(12)

        val listBox = FrameLayout(host).apply {
            background = host.box(0xff0b1727.toInt(), 12, panelBorder, 1)
            setPadding(host.dp(10), host.dp(10), host.dp(10), host.dp(10))
            list.layoutManager = LinearLayoutManager(host)
            list.itemAnimator = null
            list.adapter = adapter
            addView(list, FILL, host.dp(190))
            addView(emptyHint, FILL, WRAP)
        }
        card.addView(listBox, FILL, WRAP)
        card.gap(12)

        val addRow = host.row()
        addRow.addView(input, LinearLayout.LayoutParams(0, WRAP, 1f))
        addRow.gap(8)
        val addBtn = host.modalButton("添加") { addInput() }
        addRow.addView(addBtn)
        card.addView(addRow, FILL, WRAP)
        card.addView(errorView, FILL, WRAP)
        card.gap(14)

        val buttons = host.row()
        val clearBtn = host.modalButton("清空全部", danger = true) {
            items.clear()
            input.setText("")
            errorView.visibility = View.GONE
            refreshList()
            input.requestFocus()
        }
        neutralButton = clearBtn
        buttons.addView(clearBtn)
        buttons.spacer()
        val neg = host.modalButton("取消") { cancel() }
        val pos = host.modalButton("保存", primary = true) {
            val values = currentValuesForSave()
            posEnabled(false)
            onSave(values) { ok, err ->
                if (!isShowing) return@onSave
                posEnabled(true)
                if (ok) dismiss()
                else {
                    errorView.text = err ?: "保存失败，请检查输入"
                    errorView.visibility = View.VISIBLE
                }
            }
        }
        negativeButton = neg
        positiveButton = pos
        buttons.addView(neg)
        buttons.gap(10)
        buttons.addView(pos)
        card.addView(buttons, FILL, WRAP)

        refreshList()
        attachCard(card, widthDp = 620)
        input.post {
            if (items.isNotEmpty()) {
                list.findViewHolderForAdapterPosition(0)?.itemView?.requestFocus() ?: input.requestFocus()
            } else input.requestFocus()
        }
    }

    private fun posEnabled(enabled: Boolean) {
        positiveButton?.isEnabled = enabled
        negativeButton?.isEnabled = enabled
        neutralButton?.isEnabled = enabled
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val current = currentFocus
        if (current === input && event.keyCode in listOf(KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER)) {
            val imeVisible = ViewCompat.getRootWindowInsets(input)?.isVisible(WindowInsetsCompat.Type.ime()) == true
            if (!imeVisible) {
                if (event.action == KeyEvent.ACTION_UP && !event.isCanceled) input.performClick()
                return true
            }
        }
        return super.dispatchKeyEvent(event)
    }

    private inner class Holder(view: View) : RecyclerView.ViewHolder(view)

    private inner class KeywordAdapter : RecyclerView.Adapter<Holder>() {
        override fun getItemCount() = items.size

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): Holder {
            val row = host.row().apply {
                isFocusable = true
                minimumHeight = host.dp(40)
                setPadding(host.dp(12), host.dp(6), host.dp(12), host.dp(6))
                layoutParams = RecyclerView.LayoutParams(FILL, WRAP).apply { bottomMargin = host.dp(6) }
                addView(host.label("", 14, Color.WHITE).apply {
                    tag = "word"
                    isSingleLine = true
                    ellipsize = TextUtils.TruncateAt.END
                }, LinearLayout.LayoutParams(0, WRAP, 1f))
                addView(host.label("确认删除", 12, dangerTint, bold = true).apply {
                    tag = "hint"
                    setPadding(host.dp(10), 0, 0, 0)
                }, WRAP, WRAP)
            }
            return Holder(row)
        }

        override fun onBindViewHolder(holder: Holder, position: Int) {
            val word = items[position]
            val row = holder.itemView as LinearLayout
            val wordTv = row.findViewWithTag<TextView>("word")
            val hintTv = row.findViewWithTag<TextView>("hint")
            wordTv.text = word
            fun style(focused: Boolean) {
                row.background = if (focused) host.box(Color.WHITE, 8) else host.box(panelSurface, 8)
                wordTv.setTextColor(if (focused) ink else Color.WHITE)
                hintTv.setTextColor(if (focused) 0xffa61d34.toInt() else 0xff8598b0.toInt())
                hintTv.text = if (focused) "确认删除" else "删除"
            }
            style(row.isFocused)
            row.setOnFocusChangeListener { _, active -> style(active) }
            row.setOnClickListener {
                val idx = holder.bindingAdapterPosition
                if (idx in items.indices) {
                    items.removeAt(idx)
                    refreshList()
                    if (items.isEmpty()) input.requestFocus()
                }
            }
        }
    }
}

/** 数据导入与旧版迁移预览弹窗：顶部统计卡 + 规则说明 + 风险提示条 + 默认聚焦取消/返回。 */
internal class TvPreviewModal(
    host: Activity,
    title: String,
    stats: List<StatCard>,
    private val message: String,
    warning: String? = null,
    positiveText: String? = null,
    negativeText: String = "取消",
    neutralText: String? = null,
    secure: Boolean = false,
    private val autoDismissOnNeutral: Boolean = false,
    private val onPositive: (() -> Unit)? = null,
    private val onNeutral: (() -> Unit)? = null,
) : TvModal(host, secure) {
    data class StatCard(val label: String, val value: String, val accent: Int = sky)

    override val bodyText: String get() = message

    init {
        val card = modalCard()
        card.addView(headerBar(title), FILL, WRAP)
        card.gap(12)
        if (stats.isNotEmpty()) {
            val statsRow = host.row()
            stats.forEachIndexed { idx, stat ->
                if (idx > 0) statsRow.gap(10)
                val tile = host.column().apply {
                    gravity = Gravity.CENTER
                    background = host.box(panelSurface, 12, panelBorder, 1)
                    setPadding(host.dp(10), host.dp(10), host.dp(10), host.dp(10))
                    addView(host.label(stat.value, 22, stat.accent, bold = true).apply { gravity = Gravity.CENTER }, WRAP, WRAP)
                    gap(3)
                    addView(host.label(stat.label, 12, secondary).apply { gravity = Gravity.CENTER }, WRAP, WRAP)
                }
                statsRow.addView(tile, LinearLayout.LayoutParams(0, WRAP, 1f))
            }
            card.addView(statsRow, FILL, WRAP)
            card.gap(12)
        }
        val bodyScroll = ScrollView(host).apply {
            isFocusable = false
            addView(host.column().apply {
                addView(host.label(message, 14, 0xffd7e4f5.toInt()).apply {
                    isSingleLine = false
                    setLineSpacing(host.dp(3).toFloat(), 1f)
                }, FILL, WRAP)
                if (!warning.isNullOrBlank()) {
                    gap(10)
                    addView(host.label(warning, 13, warnTint).apply {
                        isSingleLine = false
                        background = host.box(0xff332717.toInt(), 10, warnTint, 1)
                        setPadding(host.dp(12), host.dp(8), host.dp(12), host.dp(8))
                        setLineSpacing(host.dp(2).toFloat(), 1f)
                    }, FILL, WRAP)
                }
            }, FILL, WRAP)
        }
        card.addView(bodyScroll, LinearLayout.LayoutParams(FILL, WRAP, 1f))
        card.gap(16)

        val buttons = host.row().apply { gravity = Gravity.END }
        val neg = host.modalButton(negativeText) { cancel() }
        negativeButton = neg
        buttons.addView(neg)
        if (neutralText != null) {
            buttons.gap(10)
            val neu = host.modalButton(neutralText) {
                onNeutral?.invoke()
                if (autoDismissOnNeutral && isShowing) dismiss()
            }
            neutralButton = neu
            buttons.addView(neu)
        }
        if (positiveText != null) {
            buttons.gap(10)
            val pos = host.modalButton(positiveText, primary = true) {
                onPositive?.invoke()
                if (isShowing) dismiss()
            }
            positiveButton = pos
            buttons.addView(pos)
        }
        card.addView(buttons, FILL, WRAP)
        attachCard(card, widthDp = 620)
        neg.post { neg.requestFocus() }
    }
}

/** 待确认来源序号分页网格弹窗：4 列编号网格，支持上一页/下一页/翻页键与返回预览。 */
internal class TvPagedGridModal(
    host: Activity,
    title: String,
    private val rows: List<Int>,
    private val pageSize: Int = 20,
    secure: Boolean = true,
) : TvModal(host, secure) {
    private val pages = ((rows.size + pageSize - 1) / pageSize).coerceAtLeast(1)
    private var page = 0
    private val summary = host.label("", 13, secondary)
    private val grid = RecyclerView(host)
    private val cellItems = mutableListOf<String>()
    private val adapter = CellAdapter()

    override val bodyText: String
        get() = buildString {
            appendLine("第 ${page + 1} / $pages 页　共 ${rows.size} 项")
            cellItems.forEachIndexed { idx, value ->
                if (idx > 0) append(if (idx % 4 == 0) "\n" else "　")
                append(value)
            }
        }

    private fun renderPage() {
        val start = page * pageSize
        val end = minOf(start + pageSize, rows.size)
        cellItems.clear()
        for (i in start until end) cellItems.add(rows[i].toString())
        summary.text = "第 ${page + 1} / $pages 页　共 ${rows.size} 项"
        adapter.notifyDataSetChanged()
        neutralButton?.isEnabled = page > 0
        positiveButton?.isEnabled = page < pages - 1
        if ((page == 0 && neutralButton?.hasFocus() == true) ||
            (page == pages - 1 && positiveButton?.hasFocus() == true)
        ) {
            negativeButton?.requestFocus()
        }
    }

    private fun move(delta: Int) {
        val next = (page + delta).coerceIn(0, pages - 1)
        if (next != page) {
            page = next
            renderPage()
        }
    }

    init {
        val card = modalCard()
        card.addView(headerBar(title), FILL, WRAP)
        card.gap(6)
        card.addView(summary, FILL, WRAP)
        card.gap(12)
        grid.apply {
            layoutManager = GridLayoutManager(host, 4)
            itemAnimator = null
            isFocusable = false
            adapter = this@TvPagedGridModal.adapter
            background = host.box(0xff0b1727.toInt(), 12, panelBorder, 1)
            setPadding(host.dp(10), host.dp(10), host.dp(10), host.dp(10))
        }
        card.addView(grid, FILL, WRAP)
        card.gap(14)

        val buttons = host.row().apply { gravity = Gravity.END }
        val back = host.modalButton("返回预览") { cancel() }
        negativeButton = back
        buttons.addView(back)
        if (pages > 1) {
            buttons.gap(10)
            val prev = host.modalButton("上一页") { move(-1) }
            val next = host.modalButton("下一页", primary = true) { move(1) }
            neutralButton = prev
            positiveButton = next
            buttons.addView(prev)
            buttons.gap(10)
            buttons.addView(next)
        }
        card.addView(buttons, FILL, WRAP)
        renderPage()
        attachCard(card, widthDp = 500)
        back.post { back.requestFocus() }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN) {
            when (event.keyCode) {
                KeyEvent.KEYCODE_PAGE_UP -> {
                    move(-1)
                    return true
                }
                KeyEvent.KEYCODE_PAGE_DOWN -> {
                    move(1)
                    return true
                }
            }
        }
        return super.dispatchKeyEvent(event)
    }

    private inner class Holder(view: View) : RecyclerView.ViewHolder(view)

    private inner class CellAdapter : RecyclerView.Adapter<Holder>() {
        override fun getItemCount() = cellItems.size
        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int) = Holder(
            host.label("", 15, Color.WHITE, bold = true).apply {
                gravity = Gravity.CENTER
                background = host.box(panelSurface, 8)
                minHeight = host.dp(36)
                layoutParams = RecyclerView.LayoutParams(FILL, WRAP).apply {
                    val m = host.dp(4)
                    setMargins(m, m, m, m)
                }
            }
        )

        override fun onBindViewHolder(holder: Holder, position: Int) {
            (holder.itemView as TextView).text = cellItems[position]
        }
    }
}

/** 宽屏双栏版本更新弹窗：左侧更新说明与按钮，右侧 GitHub 发布页二维码。 */
internal class TvUpdateModal(
    host: Activity,
    title: String,
    private val message: String,
    pageUrl: String,
    positiveText: String = "打开发布页",
    negativeText: String = "稍后",
    onDownload: (() -> Unit)? = null,
    private val onOpenPage: () -> Unit,
) : TvModal(host) {
    override val bodyText: String get() = message

    init {
        val card = modalCard()
        val split = host.row().apply { gravity = Gravity.TOP }
        val left = host.column()
        left.addView(headerBar(title, iconRes = R.drawable.logo), FILL, WRAP)
        left.gap(12)
        left.addView(ScrollView(host).apply {
            isFocusable = false
            addView(host.label(message, 14, 0xffd7e4f5.toInt()).apply {
                isSingleLine = false
                setLineSpacing(host.dp(3).toFloat(), 1f)
            }, FILL, WRAP)
        }, LinearLayout.LayoutParams(FILL, host.dp(170)))
        left.gap(16)
        val buttons = host.row()
        val neg = host.modalButton(negativeText) { cancel() }
        val pos = host.modalButton(positiveText, primary = true) {
            dismiss()
            (onDownload ?: onOpenPage)()
        }
        negativeButton = neg
        positiveButton = pos
        buttons.addView(neg)
        buttons.gap(10)
        if (onDownload != null) {
            val page = host.modalButton("打开发布页") { onOpenPage() }
            neutralButton = page
            buttons.addView(page)
            buttons.gap(10)
        }
        buttons.addView(pos)
        left.addView(buttons, FILL, WRAP)

        val right = host.column().apply {
            gravity = Gravity.CENTER
            background = host.box(panelSurface, 14, panelBorder, 1)
            setPadding(host.dp(16), host.dp(16), host.dp(16), host.dp(16))
        }
        val qrFrame = host.column().apply {
            gravity = Gravity.CENTER
            background = host.box(Color.WHITE, 10)
            setPadding(host.dp(8), host.dp(8), host.dp(8), host.dp(8))
        }
        val qrView = QrMatrixView(host).apply {
            contentDescription = "发布页二维码"
        }
        val encoded = runCatching { encodeQr(pageUrl) }.getOrNull()
        if (encoded != null) {
            qrView.setMatrix(encoded.side, encoded.modules)
            qrFrame.addView(qrView, host.dp(164), host.dp(164))
            right.addView(qrFrame, WRAP, WRAP)
            right.gap(10)
            right.addView(host.label("手机扫码打开发布页", 13, sky, bold = true).apply { gravity = Gravity.CENTER }, WRAP, WRAP)
            right.gap(4)
            right.addView(host.label("也可用手机下载安装包", 12, secondary).apply {
                gravity = Gravity.CENTER
                isSingleLine = false
            }, WRAP, WRAP)
        } else {
            right.addView(host.label("二维码不可用\n请使用浏览器访问", 13, secondary).apply {
                gravity = Gravity.CENTER
                isSingleLine = false
            }, WRAP, WRAP)
        }

        split.addView(left, LinearLayout.LayoutParams(0, WRAP, 1.35f))
        split.gap(18)
        split.addView(right, LinearLayout.LayoutParams(0, WRAP, 0.75f))
        card.addView(split, FILL, WRAP)
        attachCard(card, widthDp = 760)
        neg.post { neg.requestFocus() }
    }
}
