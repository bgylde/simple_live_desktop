package org.simplelive.tv

import android.app.AlertDialog
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.KeyEvent
import android.view.WindowManager
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.simplelive.android.QrMatrixView
import org.simplelive.android.notice
import org.simplelive.android.publicMessage
import org.simplelive.bridge.AccountStore
import org.simplelive.bridge.Library
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.AccountStateKind
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.LanIncomingV2
import uniffi.simple_live_ffi.LanPeer
import uniffi.simple_live_ffi.LanPendingInfo
import uniffi.simple_live_ffi.LanReceiver
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.encodeQr
import uniffi.simple_live_ffi.startLanReceiver

/** 参考 dart_simple_live TV 同步页的局域网区域：进入即监听并展示二维码，离开或后台立即释放端口。 */
@android.annotation.SuppressLint("ViewConstructor")
internal class SyncPanel(
    private val host: MainActivity,
    private val library: Library,
    private val dialogs: TvDialogs,
) : LinearLayout(host) {
    private val slot = RequestSlot()
    private val sendSlot = RequestSlot()
    private val handler = Handler(Looper.getMainLooper())
    private var receiver: LanReceiver? = null
    private var starting = false
    private var reading = false
    private var started = false
    private var generation = 0
    private var lastAddressKey = ""
    private var currentPending: LanPendingInfo? = null
    private var lastNote = "等待接收数据…"

    private val qrView = QrMatrixView(host)
    private val serviceStatus = host.label("正在启动局域网同步服务…", 16, sky, bold = true).apply {
        isSingleLine = false
        gravity = Gravity.CENTER
    }
    private val serviceHint = host.label(
        "请扫描二维码或输入 IP 地址进行连接\n建立连接后可在对方客户端选择需要同步至 TV 端的数据",
        14,
        secondary,
    ).apply {
        isSingleLine = false
        gravity = Gravity.CENTER
        setLineSpacing(host.dp(3).toFloat(), 1f)
    }
    private val inboxTitle = host.label("收件箱", 18, bold = true)
    private val inboxBody = host.label("等待接收数据…", 15, secondary).apply {
        isSingleLine = false
        setLineSpacing(host.dp(3).toFloat(), 1f)
    }
    private val inboxActions = host.row()
    private val reviewButton = host.action("查看并确认", compact = true) { receiveNext() }.apply {
        isSelected = true
    }
    private val ignoreButton = host.action("忽略", compact = true) { ignoreNext() }
    private val restartButton = host.action("刷新连接 / 重启服务", compact = true) { restart() }
    private val devicesButton = host.action("已发现局域网设备（0 台）", compact = true) { showDevices() }
    private val undoButton = host.action("撤销最近一次列表更改", compact = true) { host.sync.confirmUndo() }
    private val noteText = host.label(lastNote, 14, secondary).apply {
        isSingleLine = false
        setLineSpacing(host.dp(2).toFloat(), 1f)
    }

    private val pollTask = object : Runnable {
        override fun run() {
            if (!started) return
            poll()
            handler.postDelayed(this, 500L)
        }
    }

    init {
        orientation = HORIZONTAL
        setPadding(host.dp(6), host.dp(12), host.dp(6), host.dp(18))

        val leftCard = host.column().apply {
            gravity = Gravity.CENTER
            background = host.box(0xff101f33.toInt(), 14)
            setPadding(host.dp(20), host.dp(18), host.dp(20), host.dp(18))
            addView(host.label("局域网同步", 22, bold = true).apply { gravity = Gravity.CENTER }, WRAP, WRAP)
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
            setPadding(host.dp(18), host.dp(16), host.dp(18), host.dp(16))
            addView(inboxTitle, FILL, WRAP)
            gap(8)
            addView(inboxBody, FILL, WRAP)
            gap(12)
            addView(inboxActions, FILL, WRAP)
        }

        val actionsCard = host.column().apply {
            background = host.box(0xff101f33.toInt(), 14)
            setPadding(host.dp(18), host.dp(16), host.dp(18), host.dp(16))
            addView(host.label("设备与状态", 18, bold = true), FILL, WRAP)
            gap(10)
            addView(restartButton, FILL, WRAP)
            gap(8)
            addView(devicesButton, FILL, WRAP)
            gap(8)
            addView(undoButton, FILL, WRAP)
            gap(12)
            addView(noteText, FILL, WRAP)
        }

        val rightColumn = host.column().apply {
            addView(inboxCard, FILL, WRAP)
            gap(14)
            addView(actionsCard, FILL, WRAP)
        }

        addView(leftCard, LayoutParams(0, FILL, 0.48f))
        gap(18)
        addView(ScrollView(host).apply {
            isFocusable = false
            isSmoothScrollingEnabled = false
            addView(rightColumn, FILL, WRAP)
        }, LayoutParams(0, FILL, 0.52f))

        listOf(reviewButton, ignoreButton, restartButton, devicesButton, undoButton).forEach {
            it.gravity = Gravity.CENTER
            it.minHeight = host.dp(42)
        }
    }

    fun start() {
        if (started) return
        started = true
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
        qrView.clear()
        inboxActions.visibility = GONE
    }

    private fun beginListening() {
        if (starting) return
        starting = true
        val epoch = ++generation
        serviceStatus.text = "正在启动局域网同步服务…"
        val model = Build.MODEL.orEmpty().ifBlank { "Simple Live TV" }
        slot.run(
            work = {
                if (epoch != generation) throw LiveException.Cancelled()
                val created = startLanReceiver(model, "tv", BuildConfig.VERSION_NAME)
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
                    serviceStatus.text = "HTTP 服务未启动：请检查网络连接或端口占用后重试"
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
            handler.postDelayed(pollTask, 500L)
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
            "已发现局域网设备（${status.devices} 台）"
        } else {
            "自动发现不可用 · 手动输入 IP 发送"
        }
        val pending = runCatching { session.peekPending() }.getOrNull()
        val hadPending = currentPending != null
        currentPending = pending
        if (pending != null) {
            val suffix = if (pending.overlay) "\n对方建议覆盖原列表，请在预览中确认。" else ""
            inboxBody.text = "收到来自 ${pending.sourceIp} 的${pending.kindLabel}（共 ${pending.count} 份待处理）$suffix"
            inboxActions.visibility = VISIBLE
            reviewButton.isEnabled = !reading
            ignoreButton.isEnabled = !reading
            if (!hadPending && !dialogs.visibleDialog.let { it?.isShowing == true } && host.sync.visibleDialog == null) {
                if (hasFocus()) reviewButton.requestFocus()
            }
        } else {
            inboxBody.text = "支持同步关注列表、观看记录、弹幕屏蔽词和四平台账号。\n收到后需在本机按确认键核对才会写入。"
            inboxActions.visibility = GONE
        }
    }

    fun note(message: String) {
        lastNote = message
        noteText.text = "最近操作：$message"
    }

    private fun receiveNext() {
        val session = receiver ?: return
        if (reading) return
        reading = true
        reviewButton.isEnabled = false
        ignoreButton.isEnabled = false
        val epoch = generation
        library.run(
            work = { db -> session.receiveNextV2(db) },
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
                    is LanIncomingV2.List -> incoming.summary.plan.close()
                    is LanIncomingV2.Account -> incoming.account.close()
                    null -> Unit
                }
            },
        ) { incoming ->
            if (epoch != generation || !started || receiver !== session) {
                when (incoming) {
                    is LanIncomingV2.List -> incoming.summary.plan.close()
                    is LanIncomingV2.Account -> incoming.account.close()
                    null -> Unit
                }
                return@run
            }
            reading = false
            when (incoming) {
                is LanIncomingV2.List -> host.sync.preview(incoming.summary)
                is LanIncomingV2.Account -> host.sync.confirmSiteAccount(incoming.account) {
                    note("已切换并保存账号")
                }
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
        val items = peers.map { it.label() } + "手动输入 IP 地址发送…"
        var chosen: LanPeer? = null
        dialogs.pick(
            title = "选择局域网设备",
            items = items,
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
        val input = EditText(host).apply {
            hint = "局域网 IPv4 地址，例如 192.168.1.10"
            isSingleLine = true
        }
        dialogs.show(
            AlertDialog.Builder(host).setTitle("连接接收设备").setView(input)
                .setNegativeButton("取消", null)
                .setPositiveButton("连接") { _, _ ->
                    val address = input.text.toString().trim()
                    if (address.isNotEmpty()) connectAndSend(address = address)
                }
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
        val accounts = listOf(
            "bilibili" to "哔哩哔哩账号",
            "douyu" to "斗鱼账号",
            "huya" to "虎牙账号",
            "douyin" to "抖音账号",
        )
        val items = listOf("同步关注列表", "同步观看记录", "同步弹幕屏蔽词") +
            accounts.map { "同步${it.second}" }
        var accepted = false
        dialogs.pick(
            title = "发送到 ${info.name}（${info.address}）",
            items = items,
            onDismiss = { if (!accepted) peer.close() },
        ) { index ->
            accepted = true
            when (index) {
                0 -> confirmOverlay(peer, "关注列表") { overlay ->
                    sendList(peer, overlay) { req, db -> req.sendFollowAndTags(peer, db, overlay) }
                }
                1 -> confirmOverlay(peer, "观看记录") { overlay ->
                    sendList(peer, overlay) { req, db -> req.sendListWithOverlay(peer, db, Kind.HISTORY, overlay) }
                }
                2 -> confirmOverlay(peer, "弹幕屏蔽词") { overlay ->
                    sendList(peer, overlay) { req, db -> req.sendListWithOverlay(peer, db, Kind.KEYWORDS, overlay) }
                }
                else -> {
                    val (site, label) = accounts[index - 3]
                    sendSiteAccount(peer, site, label)
                }
            }
        }
    }

    private fun confirmOverlay(peer: LanPeer, title: String, deliver: (Boolean) -> Unit) {
        var chosen = false
        val builder = AlertDialog.Builder(host)
            .setTitle("数据覆盖 · $title")
            .setMessage("是否覆盖远端数据？")
            .setNegativeButton("取消", null)
            .setNeutralButton("不覆盖") { _, _ ->
                chosen = true
                deliver(false)
            }
            .setPositiveButton("覆盖") { _, _ ->
                chosen = true
                deliver(true)
            }
        dialogs.show(builder) { if (!chosen) peer.close() }
        dialogs.visibleDialog?.getButton(AlertDialog.BUTTON_NEGATIVE)?.requestFocus()
    }

    private fun sendList(
        peer: LanPeer,
        overlay: Boolean,
        action: (uniffi.simple_live_ffi.SiteRequest, uniffi.simple_live_ffi.LiveLibrary) -> Unit,
    ) {
        val mode = if (overlay) "覆盖" else "合并"
        note("正在发送（$mode）…")
        library.run({ it }, {
            peer.close()
            note(it.publicMessage())
            host.notice(it.publicMessage())
        }, { peer.close() }) { db ->
            sendSlot.run(
                work = { req -> action(req, db) },
                failed = { error ->
                    val msg = when (error) {
                        is LiveException.InvalidInput -> "本机列表为空，未发送"
                        is LiveException.Expired -> "设备已变化，未发送"
                        else -> "发送失败，请检查两端网络"
                    }
                    note(msg)
                    host.notice(msg)
                },
                release = { peer.close() },
            ) {
                note("对方已接收，请在对方设备核对结果")
                host.notice("对方已接收，请在对方设备核对结果")
            }
        }
    }

    private fun sendSiteAccount(peer: LanPeer, site: String, label: String) {
        if (AccountStore.snapshot(site).state != AccountStateKind.AUTHENTICATED) {
            peer.close()
            note("未登录$label")
            host.notice("未登录$label")
            return
        }
        var chosen = false
        val builder = AlertDialog.Builder(host)
            .setTitle("同步$label")
            .setMessage("将以明文 HTTP 把当前登录账号发送至 ${peer.info().address}。\n仅在可信局域网中使用，是否继续？")
            .setNegativeButton("取消", null)
            .setPositiveButton("确认发送") { _, _ ->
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
            }
        dialogs.show(builder) { if (!chosen) peer.close() }
        dialogs.visibleDialog?.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        dialogs.visibleDialog?.getButton(AlertDialog.BUTTON_NEGATIVE)?.requestFocus()
    }

    fun focusPrimary() {
        val target = if (inboxActions.visibility == VISIBLE && reviewButton.isEnabled) reviewButton else restartButton
        target.requestFocus()
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN && event.keyCode == KeyEvent.KEYCODE_DPAD_UP) {
            val focused = findFocus()
            if (focused === restartButton && inboxActions.visibility != VISIBLE) {
                return false
            }
            if (focused === reviewButton || focused === ignoreButton) {
                return false
            }
        }
        return super.dispatchKeyEvent(event)
    }
}
