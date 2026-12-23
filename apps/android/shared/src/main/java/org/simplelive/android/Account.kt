package org.simplelive.android

import android.app.Activity
import android.app.Dialog
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.Window
import android.view.WindowManager
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.simplelive.bridge.BiliCredentials
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.BiliCode
import uniffi.simple_live_ffi.BiliState
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.biliSignOut
import uniffi.simple_live_ffi.biliSignedIn
import kotlin.math.roundToInt

/** 只在用户按下扫码按钮后请求二维码。关闭弹窗或休眠时，撤销轮询并清空点阵。 */
internal class Account(private val activity: Activity, private val logo: Int = 0) {
    private val panelColor = 0xff101e30.toInt()
    private val accent = 0xff74d8ff.toInt()
    private val secondary = 0xffb2c2d6.toInt()
    private val requests = RequestSlot()
    private val handler = Handler(Looper.getMainLooper())
    private val poll = Runnable { checkLogin() }
    private var dialog: Dialog? = null
    internal val visibleDialog get() = dialog?.takeIf { it.isShowing }
    private val qr by lazy { CodeView(activity) }
    private val status by lazy {
        label("", 16, accent, true).apply { accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE }
    }
    private val controls by lazy { LinearLayout(activity) }
    private val credentials by lazy { BiliCredentials(activity) }

    private fun dp(value: Int) = (value * activity.resources.displayMetrics.density).roundToInt()

    private fun label(value: String, size: Int, tint: Int, bold: Boolean = false) = TextView(activity).apply {
        text = value
        textSize = size.toFloat()
        setTextColor(tint)
        if (bold) typeface = Typeface.DEFAULT_BOLD
    }

    private fun box(tint: Int, radius: Int) = GradientDrawable().apply {
        setColor(tint)
        cornerRadius = dp(radius).toFloat()
    }

    fun show() = show(null)

    fun show(parent: (() -> Unit)?) = with(activity) {
        if (dialog?.isShowing == true || isFinishing || isDestroyed) return@with
        stop()
        val config = resources.configuration
        val available = dp(config.screenWidthDp).takeIf { it > 0 } ?: resources.displayMetrics.widthPixels
        val width = (available - dp(32)).coerceIn(1, dp(620))
        val wide = width >= dp(552)
        val side = minOf(dp(if (wide) 178 else 206), (width - dp(44)).coerceAtLeast(1))
        controls.orientation = if (wide && config.fontScale <= 1.2f) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL
        val panel = LinearLayout(activity).apply {
            orientation = if (wide) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            setPadding(dp(22), dp(20), dp(22), dp(20))
            addView(qr, LinearLayout.LayoutParams(side, side).apply {
                if (wide) marginEnd = dp(20) else bottomMargin = dp(16)
            })
            val details = LinearLayout(activity).apply {
                orientation = LinearLayout.VERTICAL
                addView(LinearLayout(activity).apply {
                    gravity = Gravity.CENTER_VERTICAL
                    if (logo != 0) addView(ImageView(activity).apply { setImageResource(logo) },
                        LinearLayout.LayoutParams(dp(26), dp(26)).apply { marginEnd = dp(8) })
                    addView(label("哔哩哔哩账号", 20, Color.WHITE, true))
                })
                status.setPadding(0, dp(14), 0, dp(8))
                addView(status)
                addView(label("登录仅用于验证账号和获取播放线路。默认不保存登录信息，保存后可在本机手动恢复。\n虎牙、斗鱼和抖音使用访客模式。", 14, secondary).apply {
                    setLineSpacing(dp(3).toFloat(), 1f)
                    setPadding(0, 0, 0, dp(16))
                })
                addView(controls, MATCH_PARENT, WRAP_CONTENT)
            }
            if (wide) addView(details, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            else addView(details, MATCH_PARENT, WRAP_CONTENT)
        }
        val window = Dialog(activity)
        dialog = window
        window.requestWindowFeature(Window.FEATURE_NO_TITLE)
        window.window?.apply {
            addFlags(WindowManager.LayoutParams.FLAG_SECURE)
            setBackgroundDrawable(box(panelColor, 18))
        }
        window.setContentView(ScrollView(activity).apply { addView(panel, MATCH_PARENT, WRAP_CONTENT) })
        window.setOnDismissListener { if (dialog === window) stop() }
        window.restoreParentOnCancel(parent) {
            if (dialog !== window) false else {
                stop()
                true
            }
        }
        window.show()
        window.window?.setLayout(width, WRAP_CONTENT)
        status.text = "正在读取登录状态…"
        actions()
        requests.run({ biliSignedIn() }, {
            status.text = "暂时无法读取登录状态，请稍后重试"
            actions()
        }) { ready(signedIn = it) }
    }

    private fun actions(vararg options: Pair<String, () -> Unit>) {
        controls.removeAllViews()
        val vertical = controls.orientation == LinearLayout.VERTICAL
        val states = arrayOf(intArrayOf(android.R.attr.state_pressed), intArrayOf(android.R.attr.state_focused), intArrayOf())
        fun add(title: String, click: () -> Unit) {
            val primary = controls.childCount == 0
            val button = label(title, 14, Color.WHITE, true).apply {
                isFocusable = true
                gravity = Gravity.CENTER
                minHeight = dp(48)
                setPadding(dp(12), dp(6), dp(12), dp(6))
                background = StateListDrawable().apply {
                    addState(states[0], box(0xffc8edff.toInt(), 10))
                    addState(states[1], box(Color.WHITE, 10))
                    addState(states[2], box(if (primary) accent else 0xff24364e.toInt(), 10))
                }
                setTextColor(ColorStateList(states, intArrayOf(panelColor, panelColor,
                    if (primary) panelColor else Color.WHITE)))
                setOnClickListener { click() }
            }
            controls.addView(button, LinearLayout.LayoutParams(if (vertical) MATCH_PARENT else WRAP_CONTENT, WRAP_CONTENT).apply {
                if (!primary) {
                    if (vertical) topMargin = dp(8) else marginStart = dp(8)
                }
            })
        }
        for ((title, click) in options) add(title, click)
        add("返回") { dialog?.cancel() }
        controls.getChildAt(0).requestFocus()
    }

    private fun ready(message: String? = null, signedIn: Boolean = biliSignedIn()) {
        releaseCode()
        if (signedIn) {
            status.text = message ?: "本次会话已登录"
            actions("保存登录" to ::save, "退出账号" to ::signOut, "删除保存" to ::confirmDelete)
        } else {
            status.text = message ?: "正在使用访客模式"
            actions("扫码登录" to ::begin, "恢复登录" to ::restore, "删除保存" to ::confirmDelete)
        }
    }

    private fun save() {
        status.text = "正在加密保存…"
        actions()
        requests.run(credentials::save, ::storageError) { ready("已加密保存到本机") }
    }

    private fun signOut() {
        runCatching { biliSignOut() }.fold(
            { ready("已退出，已保存的登录信息仍可手动恢复") }, ::storageError
        )
    }

    private fun restore() {
        status.text = "正在核验保存的账号…"
        actions()
        requests.run(credentials::restore, ::storageError, { it?.close() }) { pending ->
            if (pending == null) return@run ready("本机未保存登录信息")
            pending.use {
                if (dialog?.isShowing == true) {
                    runCatching { it.accept() }.fold({ ready("已恢复登录") }, ::storageError)
                }
            }
        }
    }

    private fun confirmDelete() {
        status.text = "删除本机保存的登录信息并退出账号？"
        actions("取消" to { ready() }, "确认删除" to ::forget)
    }

    private fun forget() {
        actions()
        requests.run(credentials::forget, ::storageError) { ready("已删除保存的登录信息") }
    }

    private fun storageError(error: Throwable) {
        ready(when (error) {
            is LiveException.Expired -> "登录已过期，请重新扫码"
            is LiveException.Storage -> "无法访问安全存储，当前登录状态未更改"
            else -> error.publicMessage()
        })
    }

    private fun begin() {
        status.text = "正在获取二维码…"
        actions()
        requests.run(
            work = { it.biliBegin() },
            failed = ::failed,
            discard = { it.clear() }
        ) { code ->
            if (dialog?.isShowing != true) {
                code.clear()
                return@run
            }
            qr.code = code
            status.text = "请用哔哩哔哩客户端扫码"
            qr.post {
                if (qr.code != null) qr.requestRectangleOnScreen(Rect(0, 0, qr.width, qr.height), true)
            }
            handler.postDelayed(poll, 3_000)
        }
    }

    private fun checkLogin() {
        val code = qr.code ?: return
        requests.run({ it.biliPoll(code.login) }, ::failed) { state ->
            when (state) {
                BiliState.WAITING, BiliState.SCANNED -> {
                    if (state == BiliState.SCANNED) status.text = "已扫码，请在手机上确认"
                    handler.postDelayed(poll, 3_000)
                }
                BiliState.EXPIRED -> expired()
                BiliState.CONFIRMED -> {
                    if (dialog?.isShowing == true && qr.code === code) {
                        runCatching { code.login.accept() }.fold({ ready() }, ::failed)
                    }
                }
            }
        }
    }

    private fun expired() {
        releaseCode()
        status.text = "二维码已过期"
        actions("重新获取" to ::begin)
    }

    private fun failed(error: Throwable) {
        if (error is LiveException.Expired) return expired()
        releaseCode()
        status.text = error.publicMessage()
        if (error is LiveException.RateLimited) actions() else actions("重试" to ::begin)
    }

    private fun releaseCode() {
        handler.removeCallbacks(poll)
        requests.cancel()
        qr.code?.clear()
        qr.code = null
    }

    fun stop() {
        val previous = dialog ?: return
        dialog = null
        releaseCode()
        previous.dismiss()
        for (view in listOf(qr, status, controls)) {
            (view.parent as? LinearLayout)?.removeView(view)
        }
    }
}

internal fun BiliCode.clear() {
    modules.fill(0)
    login.close()
}

/** 每个模块占用整数像素。点阵不经过图片加载器、临时文件或缓存。 */
internal class CodeView(activity: Activity) : View(activity) {
    private val paint = Paint().apply { color = Color.BLACK }
    init {
        visibility = GONE
        isSaveEnabled = false
        contentDescription = "哔哩哔哩登录二维码"
    }
    var code: BiliCode? = null
        set(value) {
            field = value
            visibility = if (value == null) GONE else VISIBLE
            invalidate()
        }

    override fun onDraw(canvas: Canvas) {
        val qr = code ?: return
        val step = minOf(width, height) / qr.side
        val offset = (width - step * qr.side) / 2
        canvas.drawColor(Color.WHITE)
        qr.modules.forEachIndexed { index, module ->
            if (module.toInt() != 0) {
                val x = (offset + index % qr.side * step).toFloat()
                val y = (offset + index / qr.side * step).toFloat()
                canvas.drawRect(x, y, x + step, y + step, paint)
            }
        }
    }
}

/** 通用整数像素二维码绘制视图，供局域网同步等非敏感点阵复用，不经文件或图片缓存。 */
internal class QrMatrixView(context: android.content.Context) : View(context) {
    private val paint = Paint().apply { color = Color.BLACK }
    private var side = 0
    private var modules: ByteArray? = null

    init {
        isSaveEnabled = false
        contentDescription = "局域网同步二维码"
    }

    fun setMatrix(newSide: Int, newModules: ByteArray) {
        if (newSide <= 0 || newModules.size != newSide * newSide) return clear()
        side = newSide
        modules = newModules
        visibility = VISIBLE
        invalidate()
    }

    fun clear() {
        modules?.fill(0)
        modules = null
        side = 0
        visibility = GONE
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        val data = modules ?: return
        val grid = side
        if (grid <= 0) return
        val step = minOf(width, height) / grid
        if (step <= 0) return
        val offsetX = (width - step * grid) / 2
        val offsetY = (height - step * grid) / 2
        canvas.drawColor(Color.WHITE)
        for (i in data.indices) {
            if (data[i].toInt() != 0) {
                val x = (offsetX + i % grid * step).toFloat()
                val y = (offsetY + i / grid * step).toFloat()
                canvas.drawRect(x, y, x + step, y + step, paint)
            }
        }
    }
}
