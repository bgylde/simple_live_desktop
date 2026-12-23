package org.simplelive.mobile

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.core.graphics.ColorUtils
import kotlin.math.hypot

internal val pageLabels = linkedMapOf(
    "recommend" to "首页", "follow" to "关注", "category" to "分类", "user" to "我的",
)
internal val defaultSites = platforms.keys.toList()
internal val swatches = linkedMapOf(
    0xffef5350L to "红色", 0xff3498dbL to "蓝色", 0xfff06292L to "粉色", 0xff9575cdL to "紫色",
    0xff26c6daL to "青色", 0xff26a69aL to "青绿", 0xfffff176L to "黄色", 0xffff9800L to "橙色",
)

internal data class Appearance(
    val mode: Int = 0,
    val seed: Long = 0xff3498dbL,
    val dynamic: Boolean = false,
    val homeOrder: List<String> = pageLabels.keys.toList(),
    val siteOrder: List<String> = defaultSites,
) {
    fun save(app: MobileApp) {
        app.getSharedPreferences("appearance", Context.MODE_PRIVATE).edit()
            .putInt("ThemeMode", mode)
            .putLong("kStyleColor", seed)
            .putBoolean("kIsDynamic", dynamic)
            .putString("HomeSort", homeOrder.joinToString(","))
            .putString("SiteSort", siteOrder.joinToString(","))
            .apply()
    }
}

private fun SharedPreferences.appearance(): Appearance {
    fun order(key: String, defaults: Collection<String>): List<String> {
        val saved = getString(key, "").orEmpty().split(',').filter { it in defaults }
        return (saved + defaults).distinct()
    }
    return Appearance(
        getInt("ThemeMode", 0).coerceIn(0, 2),
        getLong("kStyleColor", 0xff3498dbL).takeIf { it in swatches } ?: 0xff3498dbL,
        getBoolean("kIsDynamic", false),
        order("HomeSort", pageLabels.keys),
        order("SiteSort", defaultSites),
    )
}

internal val LocalAppearance = compositionLocalOf { Appearance() }

@Composable
internal fun MobileTheme(app: MobileApp, content: @Composable () -> Unit) {
    val prefs = remember(app) { app.getSharedPreferences("appearance", Context.MODE_PRIVATE) }
    var appearance by remember(prefs) { mutableStateOf(prefs.appearance()) }
    DisposableEffect(prefs) {
        val listener = SharedPreferences.OnSharedPreferenceChangeListener { store, _ ->
            appearance = store.appearance()
        }
        prefs.registerOnSharedPreferenceChangeListener(listener)
        onDispose { prefs.unregisterOnSharedPreferenceChangeListener(listener) }
    }
    val dark = when (appearance.mode) {
        1 -> false
        2 -> true
        else -> isSystemInDarkTheme()
    }
    val context = LocalContext.current
    val scheme = if (appearance.dynamic && Build.VERSION.SDK_INT >= 31) {
        if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
    } else {
        remember(dark, appearance.seed) { palette(appearance.seed.toInt(), dark) }
    }
    CompositionLocalProvider(LocalAppearance provides appearance) {
        MaterialTheme(colorScheme = scheme, content = content)
    }
}

/** 固定色板使用 Lab 亮度生成明暗两套色阶，避免直接以亮黄、粉色等色块作为浅色背景上的文字。 */
private fun palette(seed: Int, dark: Boolean): ColorScheme {
    val lab = DoubleArray(3)
    ColorUtils.colorToLAB(seed, lab)
    val length = hypot(lab[1], lab[2]).coerceAtLeast(1.0)
    fun tone(light: Int, night: Int, chroma: Int = 4): Color {
        val level = if (dark) night else light
        return Color(ColorUtils.LABToColor(level.toDouble(), lab[1] * chroma / length, lab[2] * chroma / length))
    }
    return (if (dark) darkColorScheme() else lightColorScheme()).copy(
        primary = tone(40, 80, 44), onPrimary = tone(100, 20, if (dark) 30 else 0),
        primaryContainer = tone(90, 30, 23), onPrimaryContainer = tone(10, 90, 24),
        inversePrimary = tone(80, 40, 44), surfaceTint = tone(40, 80, 44),
        secondary = tone(40, 80, 16), onSecondary = tone(100, 20, if (dark) 14 else 0),
        secondaryContainer = tone(90, 30, 16), onSecondaryContainer = tone(10, 90, 16),
        outline = tone(50, 60, 8), outlineVariant = tone(80, 30, 8),
        background = tone(98, 6), onBackground = tone(10, 90),
        surface = tone(98, 6), onSurface = tone(10, 90),
        surfaceVariant = tone(90, 30, 8), onSurfaceVariant = tone(30, 80, 8),
        surfaceContainerLowest = tone(100, 4, 0), surfaceContainerLow = tone(96, 10),
        surfaceContainer = tone(94, 12), surfaceContainerHigh = tone(92, 17),
        surfaceContainerHighest = tone(90, 22), surfaceDim = tone(87, 6), surfaceBright = tone(98, 24),
        inverseSurface = tone(20, 90), inverseOnSurface = tone(95, 20),
    )
}
