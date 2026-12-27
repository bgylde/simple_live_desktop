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
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.simplelive.bridge.AccountStore
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.AccountSnapshot
import uniffi.simple_live_ffi.AccountStateKind
import uniffi.simple_live_ffi.BiliCode
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.QrCodeData
import uniffi.simple_live_ffi.QrPollStatus
import kotlin.math.roundToInt

private val SITE_LABELS = listOf(
    "bilibili" to "哔哩哔哩",
    "douyu" to "斗鱼",
    "huya" to "虎牙",
    "douyin" to "抖音",
)

private fun siteLabel(site: String): String =
    SITE_LABELS.firstOrNull { it.first == site }?.second ?: site

private fun snapshotSummary(snapshot: AccountSnapshot): String = when (snapshot.state) {
    AccountStateKind.LOGGED_OUT -> "未登录"
    AccountStateKind.VERIFYING -> snapshot.displayName?.let { "$it · 正在验证…" } ?: "正在验证…"
    AccountStateKind.AUTHENTICATED -> if (snapshot.visitorOnly) {
        snapshot.displayName ?: "自定义访客 ttwid"
    } else {
        "${snapshot.displayName ?: "已登录"} · 已登录"
    }
    AccountStateKind.PENDING_RETRY -> snapshot.displayName?.let { "$it · 网络异常，待重试" } ?: "网络异常，待重试"
    AccountStateKind.EXPIRED -> snapshot.displayName?.let { "$it · 已失效，请重新登录" } ?: "已失效，请重新登录"
    AccountStateKind.STORAGE_UNAVAILABLE -> "无法访问安全存储"
}

/** TV 端统一四平台账号弹窗：自动加密保存与启动验证、按平台提供原生扫码、全平台 Cookie 登录。 */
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
    private val heading by lazy { label("账号管理", 20, Color.WHITE, true) }
    private val status by lazy {
        label("", 16, accent, true).apply { accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE }
    }
    private val controls by lazy { LinearLayout(activity) }
    private var selectedSite: String? = null
    private var activeQr: QrCodeData? = null
    private val snapshotListener: (List<AccountSnapshot>) -> Unit = {
        if (dialog?.isShowing == true && activeQr == null) {
            selectedSite?.let(::showSite) ?: showOverview()
        }
    }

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
        val width = (available - dp(32)).coerceIn(1, dp(640))
        val wide = width >= dp(552)
        val side = minOf(dp(if (wide) 178 else 206), (width - dp(44)).coerceAtLeast(1))
        controls.orientation = LinearLayout.VERTICAL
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
                    addView(heading)
                })
                status.setPadding(0, dp(12), 0, dp(8))
                addView(status)
                addView(label("登录后自动加密保存，每次启动自动验证。退出登录将一步清空。", 14, secondary).apply {
                    setLineSpacing(dp(3).toFloat(), 1f)
                    setPadding(0, 0, 0, dp(14))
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
        AccountStore.addListener(snapshotListener)
        AccountStore.retryPending(activity)
        showOverview()
    }

    private fun actions(vararg options: Pair<String, () -> Unit>, backAction: (() -> Unit)? = null) {
        controls.removeAllViews()
        val states = arrayOf(intArrayOf(android.R.attr.state_pressed), intArrayOf(android.R.attr.state_focused), intArrayOf())
        fun add(title: String, click: () -> Unit) {
            val primary = controls.childCount == 0
            val button = label(title, 14, Color.WHITE, true).apply {
                isFocusable = true
                gravity = Gravity.CENTER
                minHeight = dp(46)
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
            controls.addView(button, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply {
                if (!primary) topMargin = dp(8)
            })
        }
        for ((title, click) in options) add(title, click)
        add("返回") { backAction?.invoke() ?: dialog?.cancel() }
        controls.getChildAt(0)?.requestFocus()
    }

    private fun showOverview() {
        releaseCode()
        selectedSite = null
        heading.text = "账号管理"
        status.text = "选择要管理的平台"
        val items = SITE_LABELS.map { (site, name) ->
            val snap = AccountStore.snapshot(site)
            "$name · ${snapshotSummary(snap)}" to { showSite(site) }
        }
        actions(*items.toTypedArray())
    }

    private fun showSite(site: String, message: String? = null) {
        releaseCode()
        selectedSite = site
        val snap = AccountStore.snapshot(site)
        heading.text = "${siteLabel(site)}账号"
        status.text = message ?: snapshotSummary(snap)
        val options = buildList {
            if (AccountStore.supportsNativeQr(site)) {
                add("扫码登录" to { beginQr(site) })
            }
            add("Cookie 登录" to { promptCookie(site) })
            if (snap.state == AccountStateKind.AUTHENTICATED ||
                snap.state == AccountStateKind.PENDING_RETRY ||
                snap.state == AccountStateKind.STORAGE_UNAVAILABLE
            ) {
                add("刷新验证" to { verifySite(site) })
                add("退出登录" to { confirmSignOut(site) })
            }
        }
        actions(*options.toTypedArray(), backAction = ::showOverview)
    }

    private fun promptCookie(site: String) {
        val hintText = if (site == "douyin") {
            "请输入抖音完整 Cookie（或单个访客 ttwid）"
        } else {
            "请输入${siteLabel(site)}完整 Cookie"
        }
        val input = EditText(activity).apply {
            hint = hintText
            isSingleLine = true
            inputType = android.text.InputType.TYPE_CLASS_TEXT or
                android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD
        }
        val sub = android.app.AlertDialog.Builder(activity)
            .setTitle("${siteLabel(site)} Cookie 登录")
            .setMessage("内容不会回显，验证成功后将自动加密保存到本机。")
            .setView(input)
            .setNegativeButton("取消", null)
            .setPositiveButton("验证并登录") { _, _ ->
                val raw = input.text.toString().trim().toByteArray(Charsets.UTF_8)
                input.setText("")
                if (raw.isEmpty()) return@setPositiveButton
                status.text = "正在核验并加密保存…"
                actions(backAction = { showSite(site) })
                requests.run(
                    work = { req -> AccountStore.loginCookie(activity, req, site, raw) },
                    failed = { err -> showSite(site, accountErrorText(err)) },
                    release = { raw.fill(0) },
                ) { snap ->
                    showSite(site, "已登录并自动保存：${snap.displayName.orEmpty()}")
                }
            }
            .create()
        sub.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        sub.show()
    }

    private fun verifySite(site: String) {
        status.text = "正在重新验证…"
        actions(backAction = { showSite(site) })
        requests.run(
            work = { req -> AccountStore.verify(activity, req, site) },
            failed = { err -> showSite(site, accountErrorText(err)) },
        ) { snap ->
            showSite(site, snapshotSummary(snap))
        }
    }

    private fun confirmSignOut(site: String) {
        status.text = "退出${siteLabel(site)}账号并清除本机保存的凭据？"
        actions(
            "取消" to { showSite(site) },
            "确认退出" to {
                status.text = "正在退出…"
                actions(backAction = ::showOverview)
                requests.run(
                    work = { AccountStore.signOut(activity, site) },
                    failed = { err -> showSite(site, accountErrorText(err)) },
                ) {
                    showSite(site, "已退出并清除保存的凭据")
                }
            },
            backAction = { showSite(site) },
        )
    }

    private fun beginQr(site: String) {
        status.text = "正在获取二维码…"
        actions(backAction = { showSite(site) })
        requests.run(
            work = { req -> AccountStore.beginQr(req, site) },
            failed = ::failed,
            discard = { it.clear() },
        ) { code ->
            if (dialog?.isShowing != true || selectedSite != site) {
                code.clear()
                return@run
            }
            activeQr = code
            qr.setMatrix(code.side, code.modules)
            status.text = "请用${siteLabel(site)}客户端扫码并确认"
            qr.post {
                if (activeQr != null) qr.requestRectangleOnScreen(Rect(0, 0, qr.width, qr.height), true)
            }
            handler.postDelayed(poll, 3_000)
        }
    }

    private fun checkLogin() {
        val code = activeQr ?: return
        val site = selectedSite ?: return
        requests.run(
            work = { req -> AccountStore.pollQr(activity, req, code.session, site) },
            failed = ::failed,
        ) { state ->
            when (state) {
                QrPollStatus.WAITING, QrPollStatus.SCANNED -> {
                    if (state == QrPollStatus.SCANNED) status.text = "已扫码，请在手机上确认"
                    handler.postDelayed(poll, 3_000)
                }
                QrPollStatus.EXPIRED -> expired(site)
                QrPollStatus.CONFIRMED -> {
                    if (dialog?.isShowing == true && activeQr === code) {
                        val snap = AccountStore.snapshot(site)
                        showSite(site, "已登录并自动保存：${snap.displayName.orEmpty()}")
                    }
                }
            }
        }
    }

    private fun expired(site: String) {
        releaseCode()
        status.text = "二维码已过期"
        actions("重新获取" to { beginQr(site) }, backAction = { showSite(site) })
    }

    private fun failed(error: Throwable) {
        val site = selectedSite ?: return showOverview()
        if (error is LiveException.Expired) return expired(site)
        releaseCode()
        status.text = accountErrorText(error)
        if (error is LiveException.RateLimited) actions(backAction = { showSite(site) })
        else actions("重试" to { beginQr(site) }, backAction = { showSite(site) })
    }

    private fun accountErrorText(error: Throwable): String = when (error) {
        is LiveException.Expired -> "登录已失效，请重新登录"
        is LiveException.Storage -> "无法访问安全存储，请检查系统设置"
        is LiveException.InvalidInput -> "Cookie 缺少必需字段或格式有误"
        is LiveException.Unsupported -> "当前平台不支持此登录方式"
        is LiveException.Malformed -> "无法核验账号，请检查登录信息"
        else -> error.publicMessage()
    }

    private fun releaseCode() {
        handler.removeCallbacks(poll)
        requests.cancel()
        activeQr?.clear()
        activeQr = null
        qr.clear()
    }

    fun stop() {
        val previous = dialog ?: return
        dialog = null
        AccountStore.removeListener(snapshotListener)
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

internal fun QrCodeData.clear() {
    modules.fill(0)
    session.close()
}

/** 每个模块占用整数像素。点阵不经过图片加载器、临时文件或缓存。 */
internal class CodeView(activity: Activity) : View(activity) {
    private val paint = Paint().apply { color = Color.BLACK }
    private var side = 0
    private var modules: ByteArray? = null

    init {
        visibility = GONE
        isSaveEnabled = false
        contentDescription = "登录二维码"
    }

    var code: BiliCode? = null
        set(value) {
            field = value
            if (value == null) clear() else setMatrix(value.side, value.modules)
        }

    var qrData: QrCodeData? = null
        set(value) {
            field = value
            if (value == null) clear() else setMatrix(value.side, value.modules)
        }

    fun setMatrix(newSide: Int, newModules: ByteArray) {
        if (newSide <= 0 || newModules.size != newSide * newSide) return clear()
        side = newSide
        modules = newModules
        visibility = VISIBLE
        invalidate()
    }

    fun clear() {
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
        val offset = (width - step * grid) / 2
        canvas.drawColor(Color.WHITE)
        data.forEachIndexed { index, module ->
            if (module.toInt() != 0) {
                val x = (offset + index % grid * step).toFloat()
                val y = (offset + index / grid * step).toFloat()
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
