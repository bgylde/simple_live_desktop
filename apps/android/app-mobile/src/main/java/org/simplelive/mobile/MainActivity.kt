package org.simplelive.mobile

import android.app.PictureInPictureParams
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle
import android.util.Rational
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import org.simplelive.android.Account
import org.simplelive.android.Exchange
import org.simplelive.android.WebDav

private val colors = darkColorScheme(
    primary = Color(0xFF74D8FF),
    onPrimary = Color(0xFF05283D),
    primaryContainer = Color(0xFF183E57),
    onPrimaryContainer = Color(0xFFC7EFFF),
    secondary = Color(0xFFBED2E9),
    secondaryContainer = Color(0xFF203D53),
    onSecondaryContainer = Color(0xFFAEECFF),
    background = Color(0xFF0C1421),
    surface = Color(0xFF101C2B),
    surfaceVariant = Color(0xFF18283A),
    onSurface = Color(0xFFF0F5FC),
    onBackground = Color(0xFFF0F5FC),
    onSurfaceVariant = Color(0xFFAABED2)
)

class MainActivity : ComponentActivity() {
    private val app get() = application as MobileApp
    private lateinit var exchange: Exchange
    private lateinit var dav: WebDav
    private lateinit var account: Account
    private var pip by mutableStateOf(false)
    private var settings by mutableStateOf(false)
    private var started = false
    private var leaving: RoomSession? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val bars = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        exchange = Exchange(this, app.library)
        dav = WebDav(this, app.library)
        account = Account(this)
        val sample = if (BuildConfig.DEBUG) intent.getStringExtra("demo")?.takeIf { it == "flv" || it == "hls" } else null
        if (sample != null && app.session == null && savedInstanceState == null) app.open(null, sample)
        setContent {
            MaterialTheme(colorScheme = colors) {
                val current = app.session
                Surface(Modifier.fillMaxSize(), color = colors.background, contentColor = colors.onBackground) {
                    if (sample == null) {
                        Home(app, onSettings = { settings = true },
                            modifier = Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing))
                    } else if (current == null) {
                        LaunchedEffect(Unit) { finish() }
                    }
                    if (current != null) key(current) {
                        PlayerScreen(current, pip, supportsPip(), { enterPip(current) }) { app.exit(current) }
                    }
                    if (settings) {
                        SettingsDialog(app, { settings = false }, account::show, exchange::menu, dav::menu)
                    }
                }
            }
        }
    }

    private fun supportsPip() = Build.VERSION.SDK_INT >= 26 &&
        packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)

    internal fun enterPip(session: RoomSession) {
        if (Build.VERSION.SDK_INT < 26 || !supportsPip() || !session.playing) return
        val ratio = Rational((session.videoAspect.coerceIn(0.42f, 2.38f) * 1000).toInt(), 1000)
        val params = PictureInPictureParams.Builder().setAspectRatio(ratio).apply {
            session.videoBounds()?.let { setSourceRectHint(it) }
            // 普通 Home 应挂起或进入听直播，只有用户点按画中画才切换。
            if (Build.VERSION.SDK_INT >= 31) setAutoEnterEnabled(false)
        }.build()
        if (!runCatching { enterPictureInPictureMode(params) }.getOrDefault(false)) {
            app.notice("系统暂时无法开启画中画")
        }
    }

    override fun onPictureInPictureModeChanged(isInPictureInPictureMode: Boolean, newConfig: Configuration) {
        super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig)
        pip = isInPictureInPictureMode
        if (pip) app.session?.interactive(chat = false, inPip = true)
    }

    override fun onStart() {
        super.onStart()
        started = true
        app.session?.show()
    }

    override fun onUserLeaveHint() {
        super.onUserLeaveHint()
        // Home 动画可能在 onStop 前就使解码器的 Surface 失效。
        if (!pip && !isInMultiWindowMode) {
            leaving = app.session?.takeIf { it.listening }?.also { it.prepareToLeave() }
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
        account.stop()
        exchange.stop()
        dav.stop()
        app.session?.hide()
        super.onStop()
    }

    override fun onDestroy() {
        if (isFinishing && !started) {
            app.session?.takeUnless { it.listening }?.let { app.exit(it) }
        }
        super.onDestroy()
    }
}
