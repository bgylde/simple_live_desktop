package org.simplelive.tv

import android.content.Context
import android.graphics.Color
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.simplelive.android.QrMatrixView
import org.simplelive.android.notice
import org.simplelive.android.publicMessage
import org.simplelive.bridge.AccountStore
import org.simplelive.bridge.Library
import org.simplelive.bridge.RequestSlot
import org.simplelive.bridge.WebDavStore
import uniffi.simple_live_ffi.AccountStateKind
import uniffi.simple_live_ffi.LanAccountPullInfoFfi
import uniffi.simple_live_ffi.LanApprovalInfoFfi
import uniffi.simple_live_ffi.LanIncomingV3
import uniffi.simple_live_ffi.LanPeer
import uniffi.simple_live_ffi.LanPendingInfo
import uniffi.simple_live_ffi.LanReceiver
import uniffi.simple_live_ffi.LanSyncModeFfi
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.SyncScopeFfi
import uniffi.simple_live_ffi.encodeQr
import uniffi.simple_live_ffi.startLanReceiverV2

private const val TV_LAN_PREFS = "simple_live_tv_lan_prefs"
private const val KEY_ASK = "ask_before_write"

/** TV 统一同步面板：左侧局域网二维码与状态，右侧收件箱/审批、WebDAV 云同步和本地备份。 */
@android.annotation.SuppressLint("ViewConstructor")
internal class SyncPanel(
    private val host: MainActivity,
    private val library: Library,
    private val dialogs: TvDialogs,
) : LinearLayout(host) {
    private val slot = RequestSlot()
    private val sendSlot = RequestSlot()
    private val handler = Handler(Looper.getMainLooper())
    private val prefs = host.getSharedPreferences(TV_LAN_PREFS, Context.MODE_PRIVATE)
    private var receiver: LanReceiver? = null
    private var starting = false
    private var reading = false
    private var started = false
    private var generation = 0
    private var lastAddressKey = ""
    private var currentPending: LanPendingInfo? = null
    private var currentApproval: LanApprovalInfoFfi? = null
    private var currentAccountPull: LanAccountPullInfoFfi? = null
    private var askBeforeWrite = prefs.getBoolean(KEY_ASK, false)
    private var lastNote = "等待接收数据…"

    private val qrView = QrMatrixView(host)
    private val serviceStatus = host.label("正在启动局域网同步服务…", 16, sky, bold = true).apply {
        isSingleLine = false
        gravity = Gravity.CENTER
    }
    private val serviceHint = host.label(
        "手机扫码后点击「一键双向同步」即可完成\n默认自动合并无损同步，离开栏目即停止监听",
        14,
        secondary,
    ).apply {
        isSingleLine = false
        gravity = Gravity.CENTER
        setLineSpacing(host.dp(3).toFloat(), 1f)
    }
    private val inboxBody = host.label("等待接收数据…", 15, secondary).apply {
        isSingleLine = false
        setLineSpacing(host.dp(3).toFloat(), 1f)
    }
    private val inboxActions = host.row()
    private val reviewButton = host.action("查看并确认", compact = true) { handlePrimaryInboxAction() }.apply {
        isSelected = true
    }
    private val ignoreButton = host.action("忽略", compact = true) { handleIgnoreInboxAction() }

    private val davStatus = host.label("", 14, secondary).apply {
        isSingleLine = false
        setLineSpacing(host.dp(2).toFloat(), 1f)
    }
    private val davPrimaryButton = host.action("配置 WebDAV", compact = true) {
        if (WebDavStore.load(host).configured) host.dav.syncNow() else host.dav.configure()
    }
    private val davAutoToggles = host.column().apply { visibility = GONE }
    private val davStartPill = host.switchPill(false)
    private val davChangePill = host.switchPill(false)
    private val davStartRow: LinearLayout = inlineToggleRow("启动时自动同步", davStartPill) {
        val cfg = WebDavStore.load(host)
        if (!cfg.configured) return@inlineToggleRow
        WebDavStore.setAutoOptions(host, !cfg.autoOnStart, cfg.autoOnChange)
        refreshDavCard()
        host.notice("已更新启动自动同步")
    }
    private val davChangeRow: LinearLayout = inlineToggleRow("变更后自动同步", davChangePill) {
        val cfg = WebDavStore.load(host)
        if (!cfg.configured) return@inlineToggleRow
        WebDavStore.setAutoOptions(host, cfg.autoOnStart, !cfg.autoOnChange)
        refreshDavCard()
        host.notice("已更新变更自动同步")
    }
    private val davMoreButton = host.action("WebDAV 与备份管理", compact = true) { host.dav.menu {} }

    private val askPill = host.switchPill(askBeforeWrite)
    private val askRow: LinearLayout = inlineToggleRow("写入前先询问", askPill) { toggleAskBeforeWrite() }
    private val restartButton = host.action("刷新 / 重启服务", compact = true) { restart() }
    private val devicesButton = host.action("已发现设备（0 台）", compact = true) { showDevices() }
    private val undoButton = host.action("撤销上次同步或导入", compact = true) { host.sync.confirmUndo() }
    private val noteText = host.label(lastNote, 14, secondary).apply {
        isSingleLine = false
        setLineSpacing(host.dp(2).toFloat(), 1f)
    }

    private val pollTask = object : Runnable {
        override fun run() {
            if (!started) return
            poll()
            handler.postDelayed(this, 450L)
        }
    }

    private fun inlineToggleRow(labelText: String, pill: TextView, click: () -> Unit): LinearLayout {
        val titleTv = host.label(labelText, 14, Color.WHITE, bold = true)
        return host.row().apply {
            isFocusable = true
            minimumHeight = host.dp(40)
            setPadding(host.dp(12), host.dp(6), host.dp(12), host.dp(6))
            addView(titleTv, LayoutParams(0, WRAP, 1f))
            addView(pill, WRAP, WRAP)
            background = host.box(panelSurface, 9, panelBorder, 1)
            setOnFocusChangeListener { _, active ->
                background = host.box(if (active) Color.WHITE else panelSurface, 9, if (active) Color.WHITE else panelBorder, 1)
                titleTv.setTextColor(if (active) ink else Color.WHITE)
                pill.tag?.let { checked -> if (checked is Boolean) updateSwitchPill(pill, checked, active) }
            }
            setOnClickListener { click() }
        }
    }

    init {
        orientation = HORIZONTAL
        setPadding(host.dp(6), host.dp(12), host.dp(6), host.dp(18))

        val leftCard = host.column().apply {
            gravity = Gravity.CENTER
            background = host.box(0xff101f33.toInt(), 14)
            setPadding(host.dp(20), host.dp(18), host.dp(20), host.dp(18))
            addView(host.label("局域网双向同步", 22, bold = true).apply { gravity = Gravity.CENTER }, WRAP, WRAP)
            gap(14)
            val qrFrame = host.column().apply {
                gravity = Gravity.CENTER
                background = host.box(0xffffffff.toInt(), 12)
                setPadding(host.dp(10), host.dp(10), host.dp(10), host.dp(10))
                addView(qrView, LayoutParams(host.dp(210), host.dp(210)))
            }
            addView(qrFrame, WRAP, WRAP)
            gap(14)
            addView(serviceStatus, FILL, WRAP)
            gap(8)
            addView(serviceHint, FILL, WRAP)
        }

        inboxActions.apply {
            addView(reviewButton)
            gap(10)
            addView(ignoreButton)
            visibility = GONE
        }

        val inboxCard = host.column().apply {
            background = host.box(0xff101f33.toInt(), 14)
            setPadding(host.dp(18), host.dp(14), host.dp(18), host.dp(14))
            addView(host.label("收件箱与确认", 17, bold = true), FILL, WRAP)
            gap(6)
            addView(inboxBody, FILL, WRAP)
            gap(10)
            addView(inboxActions, FILL, WRAP)
        }

        davAutoToggles.apply {
            addView(davStartRow, FILL, WRAP)
            gap(8)
            addView(davChangeRow, FILL, WRAP)
            gap(8)
        }

        val davCard = host.column().apply {
            background = host.box(0xff101f33.toInt(), 14)
            setPadding(host.dp(18), host.dp(14), host.dp(18), host.dp(14))
            addView(host.label("WebDAV 云同步", 17, bold = true), FILL, WRAP)
            gap(6)
            addView(davStatus, FILL, WRAP)
            gap(10)
            addView(davPrimaryButton, FILL, WRAP)
            gap(8)
            addView(davAutoToggles, FILL, WRAP)
            addView(davMoreButton, FILL, WRAP)
        }

        val actionsCard = host.column().apply {
            background = host.box(0xff101f33.toInt(), 14)
            setPadding(host.dp(18), host.dp(14), host.dp(18), host.dp(14))
            addView(host.label("设备与状态", 17, bold = true), FILL, WRAP)
            gap(8)
            addView(askRow, FILL, WRAP)
            gap(8)
            addView(devicesButton, FILL, WRAP)
            gap(8)
            addView(restartButton, FILL, WRAP)
            gap(8)
            addView(undoButton, FILL, WRAP)
            gap(10)
            addView(noteText, FILL, WRAP)
        }

        val rightColumn = host.column().apply {
            addView(inboxCard, FILL, WRAP)
            gap(12)
            addView(davCard, FILL, WRAP)
            gap(12)
            addView(actionsCard, FILL, WRAP)
        }

        addView(leftCard, LayoutParams(0, FILL, 0.46f))
        gap(18)
        addView(ScrollView(host).apply {
            isFocusable = false
            isSmoothScrollingEnabled = false
            addView(rightColumn, FILL, WRAP)
        }, LayoutParams(0, FILL, 0.54f))

        listOf(
            reviewButton, ignoreButton, davPrimaryButton, davMoreButton,
            devicesButton, restartButton, undoButton,
        ).forEach {
            it.gravity = Gravity.CENTER
            it.minHeight = host.dp(40)
        }
        refreshDavCard()
        updateAskButton()
    }

    fun refreshDavCard() {
        val cfg = WebDavStore.load(host)
        if (!cfg.configured) {
            davStatus.text = "未配置（可由手机局域网推送，或点击下方配置）"
            davPrimaryButton.text = "配置 WebDAV"
            davAutoToggles.visibility = GONE
        } else {
            val httpTag = if (cfg.isPlainHttp) " · 内网 HTTP" else ""
            davStatus.text = "${cfg.url}$httpTag\n上次同步：${cfg.formatLastSync()}"
            davPrimaryButton.text = "立即双向同步"
            davAutoToggles.visibility = VISIBLE
            davStartPill.tag = cfg.autoOnStart
            davChangePill.tag = cfg.autoOnChange
            updateSwitchPill(davStartPill, cfg.autoOnStart, davStartRow.isFocused)
            updateSwitchPill(davChangePill, cfg.autoOnChange, davChangeRow.isFocused)
        }
    }

    private fun updateAskButton() {
        askPill.tag = askBeforeWrite
        updateSwitchPill(askPill, askBeforeWrite, askRow.isFocused)
    }

    private fun toggleAskBeforeWrite() {
        askBeforeWrite = !askBeforeWrite
        prefs.edit().putBoolean(KEY_ASK, askBeforeWrite).apply()
        runCatching { receiver?.setAskBeforeWrite(askBeforeWrite) }
        updateAskButton()
    }

    fun start() {
        if (started) return
        started = true
        refreshDavCard()
        beginListening()
    }

    fun restart() {
        if (!started) {
            start()
            return
        }
        teardownReceiver()
        beginListening()
    }

    fun stop() {
        started = false
        teardownReceiver()
    }

    private fun teardownReceiver() {
        generation++
        starting = false
        reading = false
        handler.removeCallbacks(pollTask)
        dialogs.dismiss()
        slot.cancel()
        sendSlot.cancel()
        receiver?.stop()
        receiver?.close()
        receiver = null
        lastAddressKey = ""
        currentPending = null
        currentApproval = null
        qrView.clear()
        inboxActions.visibility = GONE
    }

    private fun beginListening() {
        if (starting) return
        starting = true
        val epoch = ++generation
        val ask = askBeforeWrite
        serviceStatus.text = "正在启动局域网同步服务…"
        val model = Build.MODEL.orEmpty().ifBlank { "Simple Live TV" }
        library.run({ it }, {
            if (epoch == generation) {
                starting = false
                serviceStatus.text = "数据库暂不可用"
            }
        }) { db ->
            if (epoch != generation || !started) return@run
            slot.run(
                work = {
                    if (epoch != generation) throw LiveException.Cancelled()
                    val created = startLanReceiverV2(db, model, "tv", BuildConfig.VERSION_NAME, ask)
                    if (epoch != generation) {
                        created.stop()
                        created.close()
                        throw LiveException.Cancelled()
                    }
                    created
                },
                failed = {
                    if (epoch == generation) {
                        starting = false
                        qrView.clear()
                        serviceStatus.text = "HTTP 服务未启动：请检查网络或端口占用后重试"
                    }
                },
                discard = {
                    it.stop()
                    it.close()
                },
            ) { created ->
                if (epoch != generation || !started) {
                    created.stop()
                    created.close()
                    return@run
                }
                starting = false
                receiver = created
                poll()
                handler.postDelayed(pollTask, 450L)
            }
        }
    }

    private fun poll() {
        val session = receiver ?: return
        val status = runCatching { session.status() }.getOrNull() ?: return
        val addresses = status.addresses
        val key = addresses.joinToString(";")
        if (status.receiving && addresses.isNotEmpty()) {
            serviceStatus.text = "服务已启动：${addresses.joinToString("；") { "$it:23234" }}"
            if (key != lastAddressKey) {
                lastAddressKey = key
                runCatching { encodeQr(key) }.getOrNull()?.let { qr ->
                    qrView.setMatrix(qr.side, qr.modules)
                } ?: qrView.clear()
            }
        } else if (status.receiving) {
            lastAddressKey = ""
            qrView.clear()
            serviceStatus.text = "服务已启动，未检测到可用的局域网 IPv4 地址"
        } else {
            lastAddressKey = ""
            qrView.clear()
            serviceStatus.text = "接收端口 23234 不可用，请关闭占用端口的应用后重试"
        }
        devicesButton.text = if (status.discovering) {
            "已发现设备（${status.devices} 台）"
        } else {
            "手动输入 IP 发送"
        }

        val events = runCatching { session.pollSyncedEvents() }.getOrDefault(emptyList())
        events.lastOrNull()?.let { ev ->
            val msg = "已与 ${ev.deviceName} 同步：${ev.report.summary}"
            note(msg)
            host.notice(msg)
        }

        val approval = runCatching { session.peekApproval() }.getOrNull()
        val hadApproval = currentApproval != null
        currentApproval = approval

        val pull = runCatching { session.peekAccountPull() }.getOrNull()
        val hadPull = currentAccountPull != null
        currentAccountPull = pull

        val pending = runCatching { session.peekPending() }.getOrNull()
        val hadPending = currentPending != null
        currentPending = pending

        if (pull != null) {
            val siteName = when (pull.site) {
                "bilibili" -> "哔哩哔哩账号"
                "douyu" -> "斗鱼账号"
                "huya" -> "虎牙账号"
                "douyin" -> "抖音账号"
                else -> "${pull.site} 账号"
            }
            inboxBody.text = "${pull.deviceName}（${pull.sourceIp}）请求同步本机的$siteName，是否允许？"
            reviewButton.text = "允许"
            ignoreButton.text = "拒绝"
            inboxActions.visibility = VISIBLE
            reviewButton.isEnabled = true
            ignoreButton.isEnabled = true
            if (!hadPull && dialogs.visibleDialog?.isShowing != true && host.sync.visibleDialog == null) {
                if (hasFocus()) reviewButton.requestFocus()
            }
        } else if (approval != null) {
            val desc = if (approval.mode == LanSyncModeFfi.PUSH_OVERLAY) "请求覆盖本机列表" else "请求与本机双向同步"
            inboxBody.text = "来自 ${approval.deviceName}（${approval.sourceIp}）$desc"
            reviewButton.text = "允许并同步"
            ignoreButton.text = "拒绝"
            inboxActions.visibility = VISIBLE
            reviewButton.isEnabled = true
            ignoreButton.isEnabled = true
            if (!hadApproval && dialogs.visibleDialog?.isShowing != true && host.sync.visibleDialog == null) {
                if (hasFocus()) reviewButton.requestFocus()
            }
        } else if (pending != null) {
            inboxBody.text = "收到来自 ${pending.sourceIp} 的${pending.kindLabel}（共 ${pending.count} 份待处理）"
            reviewButton.text = "查看并确认"
            ignoreButton.text = "忽略"
            inboxActions.visibility = VISIBLE
            reviewButton.isEnabled = !reading
            ignoreButton.isEnabled = !reading
            if (!hadPending && dialogs.visibleDialog?.isShowing != true && host.sync.visibleDialog == null) {
                if (hasFocus()) reviewButton.requestFocus()
            }
        } else {
            inboxBody.text = "等待同步数据…\n收到双向无损同步后将自动生效，可随时点下方撤销。"
            inboxActions.visibility = GONE
        }
    }

    fun note(message: String) {
        lastNote = message
        noteText.text = "最近操作：$message"
    }

    private fun handlePrimaryInboxAction() {
        if (currentAccountPull != null) {
            val sent = runCatching { receiver?.respondAccountPull(true) == true }.getOrDefault(false)
            currentAccountPull = null
            note(if (sent) "已允许并将账号同步给对方" else "本机未登录该平台账号")
            poll()
        } else if (currentApproval != null) {
            runCatching { receiver?.respondApproval(true) }
            currentApproval = null
            note("已允许此次局域网同步")
            poll()
        } else {
            receiveNext()
        }
    }

    private fun handleIgnoreInboxAction() {
        if (currentAccountPull != null) {
            runCatching { receiver?.respondAccountPull(false) }
            currentAccountPull = null
            note("已拒绝账号同步请求")
            poll()
        } else if (currentApproval != null) {
            runCatching { receiver?.respondApproval(false) }
            currentApproval = null
            note("已拒绝此次同步")
            poll()
        } else {
            ignoreNext()
        }
    }

    private fun receiveNext() {
        val session = receiver ?: return
        if (reading) return
        reading = true
        reviewButton.isEnabled = false
        ignoreButton.isEnabled = false
        val epoch = generation
        library.run(
            work = { db -> session.receiveNextV3(db) },
            failed = {
                if (epoch == generation) {
                    reading = false
                    note("本份数据格式无法预览，已跳过")
                    host.notice("本份数据无法预览，请检查来源格式后重发")
                    poll()
                }
            },
            discard = { incoming ->
                when (incoming) {
                    is LanIncomingV3.List -> incoming.summary.plan.close()
                    is LanIncomingV3.Account -> incoming.account.close()
                    is LanIncomingV3.WebDavConfig -> incoming.config.close()
                    null -> Unit
                }
            },
        ) { incoming ->
            if (epoch != generation || !started || receiver !== session) {
                when (incoming) {
                    is LanIncomingV3.List -> incoming.summary.plan.close()
                    is LanIncomingV3.Account -> incoming.account.close()
                    is LanIncomingV3.WebDavConfig -> incoming.config.close()
                    null -> Unit
                }
                return@run
            }
            reading = false
            when (incoming) {
                is LanIncomingV3.List -> host.sync.preview(incoming.summary)
                is LanIncomingV3.Account -> host.sync.confirmSiteAccount(incoming.account) {
                    note("已切换并保存账号")
                }
                is LanIncomingV3.WebDavConfig -> host.sync.confirmWebDavConfig(incoming.config)
                null -> Unit
            }
            poll()
        }
    }

    private fun ignoreNext() {
        val session = receiver ?: return
        if (reading) return
        val removed = runCatching { session.ignoreNext() }.getOrDefault(false)
        if (removed) {
            note("已忽略收到的数据")
            host.notice("已忽略收到的数据")
        }
        poll()
    }

    private fun showDevices() {
        val session = receiver
        val peers = runCatching { session?.devices().orEmpty() }.getOrDefault(emptyList())
        val items = buildList {
            if (peers.isNotEmpty()) {
                add(ChoiceItem("局域网发现的设备", isHeader = true))
                peers.forEach { peer ->
                    val info = peer.info()
                    add(ChoiceItem(title = info.name, subtitle = info.address))
                }
            }
            add(ChoiceItem("其他连接方式", isHeader = true))
            add(ChoiceItem(title = "手动输入 IP 地址…", subtitle = "例如 192.168.1.10"))
        }
        var chosen: LanPeer? = null
        dialogs.pickChoices(
            title = "选择局域网设备",
            items = items,
            subtitle = if (peers.isEmpty()) "暂未自动发现其他设备，可手动输入 IP 连接" else "共发现 ${peers.size} 台设备",
            onDismiss = { peers.filterNot { it === chosen }.forEach { it.close() } },
        ) { index ->
            if (index < peers.size) {
                chosen = peers[index]
                connectAndSend(discovered = chosen)
            } else {
                promptManualAddress()
            }
        }
    }

    private fun promptManualAddress() {
        dialogs.form(
            title = "连接接收设备",
            subtitle = "请确认对方已停留在「同步」页面",
            fields = listOf(
                TvFormModal.FieldSpec(
                    label = "局域网 IPv4 地址",
                    hint = "例如 192.168.1.10",
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
                    maxLength = 128,
                    imeAction = EditorInfo.IME_ACTION_DONE,
                )
            ),
            positiveText = "连接",
            negativeText = "取消",
            onSubmit = { form, values ->
                val address = values[0].trim()
                if (address.isEmpty()) {
                    form.setFieldError(0, "请输入对方设备的局域网 IP 地址")
                    return@form false
                }
                connectAndSend(address = address)
                true
            },
        )
    }

    private fun connectAndSend(address: String = "", discovered: LanPeer? = null) {
        note("正在核对设备…")
        val epoch = generation
        sendSlot.run(
            work = { if (discovered == null) it.peer(address) else it.verifyPeer(discovered) },
            failed = { error ->
                if (epoch == generation) {
                    val msg = if (error is LiveException.Expired) "设备已变化，请刷新后重选" else "连接失败，请核对地址"
                    note(msg)
                    host.notice(msg)
                }
            },
            discard = { it.close() },
            release = { discovered?.close() },
        ) { peer ->
            if (epoch == generation && started) showSendOptions(peer) else peer.close()
        }
    }

    private fun showSendOptions(peer: LanPeer) {
        val info = peer.info()
        val davConfigured = WebDavStore.load(host).configured
        val accounts = listOf(
            "bilibili" to "哔哩哔哩账号",
            "douyu" to "斗鱼账号",
            "huya" to "虎牙账号",
            "douyin" to "抖音账号",
        )
        val items = buildList {
            add(ChoiceItem("列表同步", isHeader = true))
            add(ChoiceItem("一键双向同步（全部列表）", subtitle = "无损合并关注、历史与屏蔽词"))
            add(ChoiceItem("覆盖推送至对方", subtitle = "以本机列表替换对方记录", danger = true))
            if (davConfigured) {
                add(ChoiceItem("配置推送", isHeader = true))
                add(ChoiceItem("推送本机 WebDAV 配置", subtitle = "对方确认后自动加密保存"))
            }
            add(ChoiceItem("同步平台账号", isHeader = true))
            accounts.forEach { (site, label) ->
                val snap = AccountStore.snapshot(site)
                val loggedIn = snap.state == AccountStateKind.AUTHENTICATED
                add(
                    ChoiceItem(
                        title = "推送$label",
                        subtitle = if (loggedIn) snap.displayName ?: "已登录" else "未登录",
                        siteIcon = site,
                    )
                )
            }
            add(ChoiceItem("拉取对方账号", isHeader = true))
            accounts.forEach { (_, label) ->
                add(
                    ChoiceItem(
                        title = "从对方拉取$label",
                        subtitle = "需对方确认后回传",
                    )
                )
            }
        }
        var accepted = false
        dialogs.pickChoices(
            title = "发送到 ${info.name}",
            subtitle = info.address,
            items = items,
            onDismiss = { if (!accepted) peer.close() },
        ) { index ->
            accepted = true
            val offset = if (davConfigured) 3 else 2
            when {
                index == 0 -> runV2(peer, LanSyncModeFfi.BIDIRECTIONAL)
                index == 1 -> runV2(peer, LanSyncModeFfi.PUSH_OVERLAY)
                davConfigured && index == 2 -> pushWebDav(peer)
                index < offset + accounts.size -> {
                    val (site, label) = accounts[index - offset]
                    sendSiteAccount(peer, site, label)
                }
                else -> {
                    val (site, label) = accounts[index - offset - accounts.size]
                    pullSiteAccount(peer, site, label)
                }
            }
        }
    }

    private fun pullSiteAccount(peer: LanPeer, site: String, label: String) {
        note("正在等待对方确认$label…")
        val model = Build.MODEL.orEmpty().ifBlank { "Simple Live TV" }
        sendSlot.run(
            work = { req -> req.pullSiteAccount(peer, site, model) },
            failed = { error ->
                val msg = when (error) {
                    is LiveException.Timeout -> "等待对方确认超时"
                    is LiveException.Expired -> "设备已变化，请重连"
                    else -> "对方未登录或拒绝了$label"
                }
                note(msg)
                host.notice(msg)
            },
            discard = { it.close() },
            release = { peer.close() },
        ) { account ->
            host.sync.confirmSiteAccount(account)
        }
    }

    private fun runV2(peer: LanPeer, mode: LanSyncModeFfi) {
        note("正在同步…")
        val model = Build.MODEL.orEmpty().ifBlank { "Simple Live TV" }
        library.run({ it }, {
            peer.close()
            note(it.publicMessage())
            host.notice(it.publicMessage())
        }, { peer.close() }) { db ->
            sendSlot.run(
                work = { req ->
                    req.lanSyncV2(peer, db, SyncScopeFfi(true, true, true), mode, model, "tv", BuildConfig.VERSION_NAME)
                },
                failed = { error ->
                    val msg = if (error is LiveException.Expired) "设备已变化，未同步" else "同步失败，请检查对方状态"
                    note(msg)
                    host.notice(msg)
                },
                release = { peer.close() },
            ) { report ->
                note(report.summary)
                host.notice(report.summary)
            }
        }
    }

    private fun pushWebDav(peer: LanPeer) {
        val cfg = WebDavStore.load(host)
        sendSlot.run(
            work = { req ->
                val secret = WebDavStore.loadPassword(host) ?: throw LiveException.Storage()
                try {
                    req.sendWebdavConfig(peer, cfg.url, cfg.username, secret)
                } finally {
                    secret.fill(0)
                }
            },
            failed = {
                note("推送 WebDAV 配置失败")
                host.notice("推送 WebDAV 配置失败")
            },
            release = { peer.close() },
        ) {
            note("已推送 WebDAV 配置，请在对方设备确认")
            host.notice("已推送 WebDAV 配置")
        }
    }

    private fun sendSiteAccount(peer: LanPeer, site: String, label: String) {
        if (AccountStore.snapshot(site).state != AccountStateKind.AUTHENTICATED) {
            peer.close()
            note("未登录$label")
            host.notice("未登录$label")
            return
        }
        val info = peer.info()
        var chosen = false
        dialogs.confirm(
            title = "同步$label",
            message = "将以明文 HTTP 把当前登录账号发送至对方。\n仅在可信局域网中使用，是否继续？",
            details = listOf(
                "目标设备" to info.name,
                "局域网地址" to info.address,
                "账号平台" to label,
            ),
            positiveText = "确认发送",
            negativeText = "取消",
            tone = TvConfirmModal.Tone.WARNING,
            secure = true,
            onPositive = {
                chosen = true
                note("正在发送$label…")
                sendSlot.run(
                    work = { req -> req.sendSiteAccount(peer, site) },
                    failed = { error ->
                        val msg = if (error is LiveException.NotFound) "未登录$label" else "账号发送失败"
                        note(msg)
                        host.notice(msg)
                    },
                    release = { peer.close() },
                ) {
                    note("已发送$label，请在对方设备确认切换")
                    host.notice("已发送$label")
                }
            },
            onDismiss = { if (!chosen) peer.close() },
        )
    }

    fun focusPrimary() {
        val target = if (inboxActions.visibility == VISIBLE && reviewButton.isEnabled) reviewButton else davPrimaryButton
        target.requestFocus()
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN && event.keyCode == KeyEvent.KEYCODE_DPAD_UP) {
            val focused = findFocus()
            if (focused === davPrimaryButton && inboxActions.visibility != VISIBLE) {
                return false
            }
            if (focused === reviewButton || focused === ignoreButton) {
                return false
            }
        }
        return super.dispatchKeyEvent(event)
    }
}
