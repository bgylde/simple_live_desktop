package org.simplelive.mobile

import android.app.PictureInPictureParams
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle
import android.util.Rational
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.luminance
import androidx.core.view.WindowCompat
import org.simplelive.android.Exchange
import org.simplelive.android.WebDav
import org.simplelive.android.dialogMessage
import org.simplelive.android.openReleasePage

class MainActivity : ComponentActivity() {
    private val app get() = application as MobileApp
    private lateinit var exchange: Exchange
    private lateinit var dav: WebDav
    private var pip by mutableStateOf(false)
    private var sharedText by mutableStateOf<String?>(null)
    private var started = false
    private var leaving: RoomSession? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        exchange = Exchange(
            this,
            app.library,
            onChanged = { LibraryUpdates.revision++ },
            onWebDavUpdated = { app.notifyWebDavChanged() },
        )
        dav = WebDav(
            this,
            app.library,
            onUploaded = {
                app.recordDavTransfer(upload = true)
                app.notifyWebDavChanged()
            },
        ) {
            app.recordDavTransfer(upload = false)
            LibraryUpdates.revision++
            app.notifyWebDavChanged()
        }
        val sample = if (BuildConfig.DEBUG) intent.getStringExtra("demo")?.takeIf { it == "flv" || it == "hls" } else null
        if (savedInstanceState == null) {
            receiveShare(intent)
            receiveNotificationOpen(intent)
        }
        if (sample == null && savedInstanceState == null) {
            app.updates.scheduleAutoCheck()
            app.webDavAutoSync.syncOnStart()
        }
        if (sample != null && app.session == null && savedInstanceState == null) {
            app.open(null, sample, muted = intent.getBooleanExtra("demoMuted", false))
        }
        setContent {
            MobileTheme(app) {
                val current = app.session
                if (Build.VERSION.SDK_INT >= 31) {
                    LaunchedEffect(
                        current,
                        current?.playing,
                        current?.listening,
                        current?.options?.autoPipOnExit,
                    ) {
                        syncAutoPipParams(current)
                    }
                }
                var updateState by remember { mutableStateOf(app.updates.state) }
                DisposableEffect(app.updates) {
                    val listener: (org.simplelive.android.UpdateUiState) -> Unit = { updateState = it }
                    app.updates.addListener(listener)
                    onDispose { app.updates.removeListener(listener) }
                }
                val light = MaterialTheme.colorScheme.surface.luminance() > .5f
                SideEffect {
                    WindowCompat.getInsetsController(window, window.decorView).apply {
                        isAppearanceLightStatusBars = light
                        isAppearanceLightNavigationBars = light
                    }
                }
                CompositionLocalProvider(LocalFold provides rememberFold(this)) {
                    Surface(Modifier.fillMaxSize()) {
                        if (sample == null) {
                            Home(app, exchange, dav, sharedText) { sharedText = null }
                            if (current == null) {
                                FirstRunStatement(app)
                                val prompt = updateState.prompt
                                if (!pip && prompt != null) AlertDialog(
                                    onDismissRequest = { app.updates.consumePrompt() },
                                    title = { Text("发现 Simple Live 新版本 ${prompt.version}") },
                                    text = { Text(prompt.dialogMessage(BuildConfig.VERSION_NAME)) },
                                    dismissButton = {
                                        TextButton(onClick = { app.updates.consumePrompt() }) { Text("稍后") }
                                    },
                                    confirmButton = {
                                        TextButton(onClick = {
                                            app.updates.consumePrompt()
                                            if (!openReleasePage(this@MainActivity, prompt.page)) {
                                                app.notice("没有可打开下载页面的浏览器")
                                            }
                                        }) { Text("更新") }
                                    },
                                )
                            }
                        } else if (current == null) {
                            LaunchedEffect(Unit) { finish() }
                        }
                        if (current != null) key(current) {
                            PlayerScreen(current, pip, supportsPip(), { enterPip(current) }) { app.exit(current) }
                            if (sharedText != null && !pip) AlertDialog(
                                onDismissRequest = { sharedText = null },
                                title = { Text("打开分享内容？") },
                                text = { Text("将停止当前播放并前往链接解析。") },
                                confirmButton = { TextButton(onClick = { app.exit(current) }) { Text("前往") } },
                                dismissButton = { TextButton(onClick = { sharedText = null }) { Text("取消") } },
                            )
                        }
                    }
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        receiveShare(intent)
        receiveNotificationOpen(intent)
    }

    private fun receiveNotificationOpen(intent: Intent) {
        val site = intent.getStringExtra(EXTRA_OPEN_SITE) ?: return
        val roomId = intent.getStringExtra(EXTRA_OPEN_ROOM_ID) ?: return
        intent.removeExtra(EXTRA_OPEN_SITE)
        intent.removeExtra(EXTRA_OPEN_ROOM_ID)
        app.open(
            uniffi.simple_live_ffi.RoomInfo(
                site = site,
                id = roomId,
                anchor = roomId,
                title = "",
                cover = "",
                avatar = "",
                online = 0L,
                live = true,
            )
        )
    }

    private fun receiveShare(intent: Intent) {
        if (intent.action != Intent.ACTION_SEND || intent.type != "text/plain") return
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
        intent.removeExtra(Intent.EXTRA_TEXT)
        if (text.isNullOrBlank() || text.length > 8192) app.notice("分享内容为空或过长")
        else sharedText = text
    }

    private fun supportsPip() = Build.VERSION.SDK_INT >= 26 &&
        packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)

    private fun syncAutoPipParams(session: RoomSession?) {
        if (Build.VERSION.SDK_INT < 31 || !supportsPip()) return
        val active = session != null && session.playing && !session.listening && session.options.autoPipOnExit
        val builder = PictureInPictureParams.Builder().setAutoEnterEnabled(active)
        if (active && session != null) {
            builder.setAspectRatio(Rational((session.displayAspect.coerceIn(0.42f, 2.38f) * 1000).toInt(), 1000))
            session.videoBounds()?.let { builder.setSourceRectHint(it) }
        }
        runCatching { setPictureInPictureParams(builder.build()) }
    }

    internal fun enterPip(session: RoomSession) {
        if (Build.VERSION.SDK_INT < 26 || !supportsPip() || !session.playing) return
        val ratio = Rational((session.displayAspect.coerceIn(0.42f, 2.38f) * 1000).toInt(), 1000)
        val params = PictureInPictureParams.Builder().setAspectRatio(ratio).apply {
            session.videoBounds()?.let { setSourceRectHint(it) }
            if (Build.VERSION.SDK_INT >= 31) {
                setAutoEnterEnabled(session.options.autoPipOnExit && session.playing && !session.listening)
            }
        }.build()
        if (!runCatching { enterPictureInPictureMode(params) }.getOrDefault(false)) {
            app.notice("系统暂时无法开启画中画")
        }
    }

    override fun onPictureInPictureModeChanged(isInPictureInPictureMode: Boolean, newConfig: Configuration) {
        super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig)
        pip = isInPictureInPictureMode
        if (pip) {
            app.session?.interactive(chat = false, inPip = true)
        } else if (!started) {
            // 用户点击小窗关闭按钮会退出 PiP 且处于不可见态，立即释放会话避免后台泄漏。
            app.session?.let { app.exit(it) }
        }
    }

    override fun onStart() {
        super.onStart()
        started = true
        app.session?.show()
    }

    override fun onUserLeaveHint() {
        super.onUserLeaveHint()
        if (!pip && !isInMultiWindowMode) {
            val current = app.session
            if (current != null && current.playing && current.options.autoPipOnExit && !current.listening && supportsPip()) {
                enterPip(current)
                return
            }
            // Home 动画可能在 onStop 前就使解码器的 Surface 失效。
            leaving = current?.takeIf { it.listening }?.also { it.prepareToLeave() }
        }
    }

    override fun onResume() {
        super.onResume()
        // 用户中途取消离开时没有 onStop/onStart。
        leaving?.takeIf { it === app.session }?.cancelLeave()
        leaving = null
    }

    override fun onStop() {
        started = false
        leaving = null
        exchange.stop()
        dav.stop()
        app.session?.hide()
        super.onStop()
    }

    override fun onDestroy() {
        if (isFinishing && !started) {
            app.webDavAutoSync.stop()
            app.session?.takeUnless { it.listening }?.let { app.exit(it) }
        }
        super.onDestroy()
    }
}
