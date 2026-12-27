package org.simplelive.tv

import android.app.Activity
import android.graphics.Color
import android.graphics.Rect
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import org.simplelive.android.CodeView
import org.simplelive.android.clear
import org.simplelive.android.notice
import org.simplelive.android.publicMessage
import org.simplelive.bridge.AccountStore
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.AccountSnapshot
import uniffi.simple_live_ffi.AccountStateKind
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.QrCodeData
import uniffi.simple_live_ffi.QrPollStatus

private fun tvAccountSummary(snapshot: AccountSnapshot): String = when (snapshot.state) {
    AccountStateKind.LOGGED_OUT -> "未登录"
    AccountStateKind.VERIFYING -> snapshot.displayName?.let { "$it · 验证中…" } ?: "验证中…"
    AccountStateKind.AUTHENTICATED -> if (snapshot.visitorOnly) {
        snapshot.displayName ?: "自定义访客 ttwid"
    } else {
        "${snapshot.displayName ?: "已登录"} · 已登录"
    }
    AccountStateKind.PENDING_RETRY -> snapshot.displayName?.let { "$it · 网络异常，待重试" } ?: "网络异常，待重试"
    AccountStateKind.EXPIRED -> snapshot.displayName?.let { "$it · 已失效，请重新登录" } ?: "已失效，请重新登录"
    AccountStateKind.STORAGE_UNAVAILABLE -> "无法访问安全存储"
}

private fun tvAccountTint(snapshot: AccountSnapshot): Int = when (snapshot.state) {
    AccountStateKind.AUTHENTICATED -> 0xff62e2b4.toInt()
    AccountStateKind.VERIFYING -> sky
    AccountStateKind.PENDING_RETRY -> warnTint
    AccountStateKind.EXPIRED, AccountStateKind.STORAGE_UNAVAILABLE -> dangerTint
    AccountStateKind.LOGGED_OUT -> secondary
}

/**
 * 内嵌于设置页右侧的 TV 账号管理区：
 * 四平台卡片平铺展示各自图标，进入详情原地扫码或弹掩码 Cookie 表单，动态开启防截屏。
 */
@android.annotation.SuppressLint("ViewConstructor")
internal class TvAccountSection(
    private val host: Activity,
    private val dialogs: TvDialogs,
    private val onExitToRail: () -> Unit,
) : LinearLayout(host) {
    private val requests = RequestSlot()
    private val handler = Handler(Looper.getMainLooper())
    private val poll = Runnable { checkLogin() }
    private var selectedSite: String? = null
    private var activeQr: QrCodeData? = null
    private var douyinModal: DouyinQrModal? = null
    private var secureApplied = false
    private var active = false
    private val qrView = CodeView(host)
    private val qrFrame = host.column().apply {
        background = host.box(Color.WHITE, 10)
        setPadding(host.dp(8), host.dp(8), host.dp(8), host.dp(8))
        addView(qrView, host.dp(168), host.dp(168))
    }

    private val snapshotListener: (List<AccountSnapshot>) -> Unit = {
        if (active && activeQr == null && douyinModal == null) {
            selectedSite?.let { renderSite(it) } ?: renderOverview()
        }
    }

    init {
        orientation = VERTICAL
        setPadding(0, host.dp(6), 0, host.dp(8))
    }

    val inDetail: Boolean get() = selectedSite != null

    fun start() {
        if (active) return
        active = true
        AccountStore.addListener(snapshotListener)
        AccountStore.retryPending(host)
        renderOverview()
    }

    fun stop() {
        active = false
        AccountStore.removeListener(snapshotListener)
        releaseQr()
        setSecure(false)
        selectedSite = null
    }

    fun back(): Boolean {
        if (selectedSite == null) return false
        releaseQr()
        renderOverview(focusFirst = true)
        return true
    }

    fun focusPrimary() {
        if (selectedSite == null) {
            findViewWithTag<View>("site_bilibili")?.requestFocus() ?: findChildFocusable()?.requestFocus()
        } else {
            findChildFocusable()?.requestFocus()
        }
    }

    private fun findChildFocusable(): View? {
        for (i in 0 until childCount) {
            val child = getChildAt(i)
            val focus = child.findFocus()
            if (focus != null) return focus
            val list = ArrayList<View>()
            child.addFocusables(list, View.FOCUS_DOWN)
            if (list.isNotEmpty()) return list.first()
        }
        return null
    }

    private fun setSecure(enable: Boolean) {
        if (secureApplied == enable) return
        secureApplied = enable
        if (enable) host.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        else host.window?.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }

    private fun releaseQr() {
        douyinModal?.dismiss()
        douyinModal = null
        handler.removeCallbacks(poll)
        requests.cancel()
        activeQr?.clear()
        activeQr = null
        qrView.clear()
        (qrFrame.parent as? LinearLayout)?.removeView(qrFrame)
    }

    private fun renderOverview(focusFirst: Boolean = false) {
        selectedSite = null
        setSecure(false)
        releaseQr()
        removeAllViews()
        addView(host.label("选择平台管理账号，登录后自动加密保存并随启动校验。", 13, secondary).apply {
            isSingleLine = false
        }, FILL, WRAP)
        gap(12)
        val entries = sites.entries.toList()
        var firstCard: View? = null
        for (rowIdx in entries.indices step 2) {
            val line = host.row()
            for (offset in 0..1) {
                val entry = entries.getOrNull(rowIdx + offset)
                if (offset > 0) line.gap(12)
                if (entry == null) {
                    line.addView(View(host), LayoutParams(0, 1, 1f))
                    continue
                }
                val (site, name) = entry
                val snap = AccountStore.snapshot(site)
                val card = buildPlatformCard(site, name, snap)
                if (firstCard == null) firstCard = card
                line.addView(card, LayoutParams(0, WRAP, 1f))
            }
            addView(line, FILL, WRAP)
            gap(12)
        }
        addView(host.label("提示：遥控器输入 Cookie 较繁琐，推荐在手机端登录后经「同步」栏目局域网推送。", 12, 0xff8ea6c7.toInt()).apply {
            isSingleLine = false
            background = host.box(0xff122338.toInt(), 10)
            setPadding(host.dp(12), host.dp(9), host.dp(12), host.dp(9))
        }, FILL, WRAP)
        if (focusFirst) firstCard?.post { firstCard.requestFocus() }
    }

    private fun buildPlatformCard(site: String, name: String, snap: AccountSnapshot): View {
        val statusText = tvAccountSummary(snap)
        val statusTint = tvAccountTint(snap)
        return host.row().apply {
            tag = "site_$site"
            isFocusable = true
            minimumHeight = host.dp(74)
            setPadding(host.dp(14), host.dp(12), host.dp(14), host.dp(12))
            val icon = ImageView(host).apply {
                setImageDrawable(host.siteIconDrawable(site, 34))
                scaleType = ImageView.ScaleType.FIT_CENTER
            }
            addView(icon, host.dp(36), host.dp(36))
            gap(12)
            val nameTv = host.label(name, 16, Color.WHITE, bold = true)
            val statusTv = host.label(statusText, 12, statusTint).apply {
                isSingleLine = false
                maxLines = 2
                setPadding(0, host.dp(4), 0, 0)
            }
            addView(host.column().apply {
                addView(nameTv, FILL, WRAP)
                addView(statusTv, FILL, WRAP)
            }, LayoutParams(0, WRAP, 1f))
            val arrowTv = host.label("›", 20, secondary, bold = true)
            addView(arrowTv, WRAP, WRAP)

            fun style(focused: Boolean) {
                background = if (focused) host.box(Color.WHITE, 12) else host.box(panelSurface, 12, panelBorder, 1)
                nameTv.setTextColor(if (focused) ink else Color.WHITE)
                statusTv.setTextColor(if (focused) 0xff165679.toInt() else statusTint)
                arrowTv.setTextColor(if (focused) ink else secondary)
            }
            style(false)
            setOnFocusChangeListener { _, activeFocus -> style(activeFocus) }
            setOnClickListener { renderSite(site, focusFirst = true) }
        }
    }

    private fun renderSite(site: String, message: String? = null, focusFirst: Boolean = false) {
        releaseQr()
        selectedSite = site
        setSecure(true)
        removeAllViews()

        val name = sites[site] ?: site
        val snap = AccountStore.snapshot(site)

        val backBtn = host.action("‹ 返回账号列表", compact = true) {
            renderOverview(focusFirst = true)
        }
        addView(host.row().apply {
            addView(backBtn)
            spacer()
        }, FILL, WRAP)
        gap(12)

        val header = host.row().apply {
            background = host.box(panelSurface, 12, panelBorder, 1)
            setPadding(host.dp(16), host.dp(14), host.dp(16), host.dp(14))
            addView(ImageView(host).apply {
                setImageDrawable(host.siteIconDrawable(site, 38))
                scaleType = ImageView.ScaleType.FIT_CENTER
            }, host.dp(40), host.dp(40))
            gap(14)
            addView(host.column().apply {
                addView(host.label("${name}账号", 18, Color.WHITE, bold = true), FILL, WRAP)
                gap(4)
                addView(host.label(message ?: tvAccountSummary(snap), 14, message?.let { sky } ?: tvAccountTint(snap)).apply {
                    tag = "account_status"
                    isSingleLine = false
                }, FILL, WRAP)
            }, LayoutParams(0, WRAP, 1f))
        }
        addView(header, FILL, WRAP)
        gap(14)

        val contentRow = host.row().apply { gravity = Gravity.TOP }
        val actionCol = host.column()
        val qrCol = host.column().apply {
            gravity = Gravity.CENTER
            background = host.box(panelSurface, 12, panelBorder, 1)
            setPadding(host.dp(14), host.dp(14), host.dp(14), host.dp(14))
            visibility = GONE
            tag = "qr_container"
        }
        qrCol.gap(8)
        qrCol.addView(host.label("请使用${name}客户端扫码", 12, secondary).apply { gravity = Gravity.CENTER }, WRAP, WRAP)

        val statusTv = header.findViewWithTag<TextView>("account_status")
        val buttons = mutableListOf<View>()
        fun addAction(title: String, primary: Boolean = false, danger: Boolean = false, click: () -> Unit) {
            val btn = host.modalButton(title, primary = primary, danger = danger, click = click)
            btn.gravity = Gravity.CENTER
            actionCol.addView(btn, LayoutParams(FILL, WRAP).apply { bottomMargin = host.dp(8) })
            buttons.add(btn)
        }
        val nativeQr = AccountStore.supportsNativeQr(site)
        if (nativeQr) {
            addAction("扫码登录", primary = true) { beginQr(site, statusTv, qrCol) }
        } else if (site == "douyin") {
            addAction("扫码登录", primary = true) { openDouyin(statusTv) }
        }
        addAction("Cookie 登录", primary = !nativeQr && site != "douyin") { promptCookie(site) }
        if (snap.state == AccountStateKind.AUTHENTICATED ||
            snap.state == AccountStateKind.PENDING_RETRY ||
            snap.state == AccountStateKind.STORAGE_UNAVAILABLE
        ) {
            addAction("刷新验证") { verifySite(site, statusTv) }
            addAction("退出登录", danger = true) { confirmSignOut(site) }
        }

        contentRow.addView(actionCol, LayoutParams(0, WRAP, 1f))
        contentRow.gap(14)
        contentRow.addView(qrCol, WRAP, WRAP)
        addView(contentRow, FILL, WRAP)

        gap(10)
        addView(host.label("已开启防截屏保护。退出登录将一步清空本机保存的加密凭据。", 12, 0xff8ea6c7.toInt()).apply {
            isSingleLine = false
        }, FILL, WRAP)

        if (focusFirst) (buttons.firstOrNull() ?: backBtn).post { (buttons.firstOrNull() ?: backBtn).requestFocus() }
    }

    private fun openDouyin(status: TextView) {
        releaseQr()
        val modal = runCatching {
            DouyinQrModal(host) { bytes ->
                if (!active || selectedSite != "douyin" || douyinModal?.isShowing != true) {
                    bytes.fill(0)
                    return@DouyinQrModal
                }
                douyinModal?.dismiss()
                status.text = "正在核验抖音账号…"
                requests.run(
                    work = { AccountStore.loginCookie(host, it, "douyin", bytes) },
                    release = { bytes.fill(0) },
                    failed = { error ->
                        if (active && selectedSite == "douyin") renderSite("douyin", accountErrorText(error), true)
                    },
                ) { snap ->
                    if (active && selectedSite == "douyin") renderSite("douyin", tvAccountSummary(snap), true)
                }
            }
        }.getOrElse {
            status.text = "此设备无法加载网页组件，可在手机端登录后同步账号"
            return
        }
        douyinModal = modal
        dialogs.show(modal) {
            modal.release()
            if (douyinModal === modal) douyinModal = null
        }
    }

    private fun beginQr(site: String, statusTv: TextView, qrContainer: LinearLayout) {
        releaseQr()
        qrContainer.visibility = GONE
        statusTv.text = "正在获取二维码…"
        statusTv.setTextColor(sky)
        requests.run(
            work = { req -> AccountStore.beginQr(req, site) },
            failed = { err -> qrFailed(site, err, statusTv, qrContainer) },
            discard = { it.clear() },
        ) { code ->
            if (!active || selectedSite != site) {
                code.clear()
                return@run
            }
            activeQr = code
            qrContainer.addView(qrFrame, 0, LayoutParams(WRAP, WRAP))
            qrView.setMatrix(code.side, code.modules)
            qrContainer.visibility = VISIBLE
            statusTv.text = "请用${sites[site]}客户端扫码并确认"
            qrView.post {
                if (activeQr != null) qrView.requestRectangleOnScreen(Rect(0, 0, qrView.width, qrView.height), true)
            }
            handler.postDelayed(poll, 3_000)
        }
    }

    private fun checkLogin() {
        val code = activeQr ?: return
        val site = selectedSite ?: return
        val statusTv = findViewWithTag<TextView>("account_status") ?: return
        val qrContainer = findViewWithTag<LinearLayout>("qr_container") ?: return
        requests.run(
            work = { req -> AccountStore.pollQr(host, req, code.session, site) },
            failed = { err -> qrFailed(site, err, statusTv, qrContainer) },
        ) { state ->
            when (state) {
                QrPollStatus.WAITING, QrPollStatus.SCANNED -> {
                    if (state == QrPollStatus.SCANNED) statusTv.text = "已扫码，请在手机上确认"
                    handler.postDelayed(poll, 3_000)
                }
                QrPollStatus.EXPIRED -> {
                    releaseQr()
                    qrContainer.visibility = GONE
                    statusTv.text = "二维码已过期，请点击「扫码登录」重新获取"
                    statusTv.setTextColor(warnTint)
                }
                QrPollStatus.CONFIRMED -> {
                    if (active && activeQr === code) {
                        val snap = AccountStore.snapshot(site)
                        renderSite(site, "已登录并自动保存：${snap.displayName.orEmpty()}", focusFirst = true)
                    }
                }
            }
        }
    }

    private fun qrFailed(site: String, error: Throwable, statusTv: TextView, qrContainer: LinearLayout) {
        if (!active || selectedSite != site) return
        if (error is LiveException.Expired) {
            releaseQr()
            qrContainer.visibility = GONE
            statusTv.text = "二维码已过期，请重新获取"
            statusTv.setTextColor(warnTint)
            return
        }
        releaseQr()
        qrContainer.visibility = GONE
        statusTv.text = accountErrorText(error)
        statusTv.setTextColor(dangerTint)
    }

    private fun promptCookie(site: String) {
        val name = sites[site] ?: site
        val hintText = if (site == "douyin") {
            "完整 Cookie（或单个访客 ttwid）"
        } else {
            "${name}完整 Cookie"
        }
        dialogs.form(
            title = "$name Cookie 登录",
            subtitle = "内容不会回显，验证成功后将自动加密保存到本机。",
            helperNote = "遥控器粘贴不便时，推荐在手机端登录后经「同步」栏目局域网推送此平台账号。",
            fields = listOf(
                TvFormModal.FieldSpec(
                    label = "Cookie 凭据",
                    hint = hintText,
                    inputType = InputType.TYPE_CLASS_TEXT,
                    password = true,
                    maxLength = 16384,
                )
            ),
            positiveText = "验证并登录",
            negativeText = "取消",
            secure = true,
            onSubmit = { modal, values ->
                val raw = values[0].trim().toByteArray(Charsets.UTF_8)
                if (raw.isEmpty()) {
                    modal.setFieldError(0, "请输入 Cookie 内容")
                    return@form false
                }
                findViewWithTag<TextView>("account_status")?.text = "正在核验并加密保存…"
                requests.run(
                    work = { req -> AccountStore.loginCookie(host, req, site, raw) },
                    failed = { err ->
                        if (active && selectedSite == site) renderSite(site, accountErrorText(err), focusFirst = true)
                    },
                    release = { raw.fill(0) },
                ) { snap ->
                    if (active && selectedSite == site) {
                        renderSite(site, "已登录并自动保存：${snap.displayName.orEmpty()}", focusFirst = true)
                    }
                }
                true
            },
        )
    }

    private fun verifySite(site: String, statusTv: TextView) {
        statusTv.text = "正在重新验证…"
        statusTv.setTextColor(sky)
        requests.run(
            work = { req -> AccountStore.verify(host, req, site) },
            failed = { err ->
                if (active && selectedSite == site) renderSite(site, accountErrorText(err), focusFirst = true)
            },
        ) { snap ->
            if (active && selectedSite == site) renderSite(site, tvAccountSummary(snap), focusFirst = true)
        }
    }

    private fun confirmSignOut(site: String) {
        val name = sites[site] ?: site
        dialogs.confirm(
            title = "退出${name}账号？",
            message = "退出后将一步清空本机加密保存的登录凭据。",
            positiveText = "确认退出",
            negativeText = "取消",
            tone = TvConfirmModal.Tone.DANGER,
            secure = true,
            onPositive = {
                findViewWithTag<TextView>("account_status")?.text = "正在退出…"
                requests.run(
                    work = { AccountStore.signOut(host, site) },
                    failed = { err ->
                        if (active && selectedSite == site) {
                            host.notice(accountErrorText(err))
                            renderSite(site, accountErrorText(err), focusFirst = true)
                        }
                    },
                ) {
                    if (active && selectedSite == site) {
                        renderSite(site, "已退出并清除保存的凭据", focusFirst = true)
                    }
                }
            },
        )
    }

    private fun accountErrorText(error: Throwable): String = when (error) {
        is LiveException.Cancelled -> "已取消登录"
        is LiveException.Expired -> "登录已失效，请重新登录"
        is LiveException.Storage -> "无法访问安全存储，请检查系统设置"
        is LiveException.InvalidInput -> "Cookie 缺少必需字段或格式有误"
        is LiveException.Unsupported -> "当前平台不支持此登录方式"
        is LiveException.Malformed -> "无法核验账号，请检查登录信息"
        else -> error.publicMessage()
    }
}
