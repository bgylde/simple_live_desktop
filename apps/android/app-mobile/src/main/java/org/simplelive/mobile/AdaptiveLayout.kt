package org.simplelive.mobile

import android.app.Activity
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.window.layout.FoldingFeature
import androidx.window.layout.WindowInfoTracker
import androidx.window.layout.WindowLayoutInfo

/** 相对窗口原点的铰链区域。桌面模式的横向折痕即使宽度为零也分隔两个操作面。 */
internal data class FoldGap(val vertical: Boolean, val start: Dp, val end: Dp)
internal val LocalFold = compositionLocalOf<FoldGap?> { null }

@Composable
internal fun rememberFold(host: Activity): FoldGap? {
    val layout by remember(host) {
        WindowInfoTracker.getOrCreate(host).windowLayoutInfo(host)
    }.collectAsStateWithLifecycle(initialValue = null as WindowLayoutInfo?)
    val fold = layout?.displayFeatures?.filterIsInstance<FoldingFeature>()?.firstOrNull {
        it.isSeparating || it.occlusionType == FoldingFeature.OcclusionType.FULL
    } ?: return null
    return with(LocalDensity.current) {
        val bounds = fold.bounds
        if (fold.orientation == FoldingFeature.Orientation.VERTICAL) {
            FoldGap(true, bounds.left.toDp(), bounds.right.toDp())
        } else FoldGap(false, bounds.top.toDp(), bounds.bottom.toDp())
    }
}

/** 在安全区域内定位分隔线，先扣除状态栏/挖孔偏移，软键盘只收缩所在操作面。 */
@Composable
internal fun AdaptiveDirectory(
    detailOpen: Boolean,
    main: @Composable (Boolean) -> Unit,
    companion: @Composable () -> Unit,
    detail: @Composable () -> Unit,
) {
    val safe = WindowInsets.systemBars.union(WindowInsets.displayCutout)
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    val fold = LocalFold.current
    val offset = with(density) {
        (if (fold?.vertical == true) safe.getLeft(this, direction) else safe.getTop(this)).toDp()
    }
    BoxWithConstraints(Modifier.fillMaxSize().windowInsetsPadding(safe)) {
        val gap = fold?.let { FoldGap(it.vertical, it.start - offset, it.end - offset) }
            ?.takeIf { it.start > 0.dp && it.end < (if (it.vertical) maxWidth else maxHeight) }
        val split = gap ?: if (detailOpen && maxWidth >= 960.dp && maxHeight >= 400.dp) {
            val divider = (maxWidth * .43f).coerceAtMost(540.dp)
            FoldGap(true, divider, divider + 1.dp)
        } else null
        val full = Modifier.fillMaxSize()
        val first = when {
            split == null -> full
            split.vertical -> full.absolutePadding(right = maxWidth - split.start + 1.dp)
            else -> full.padding(bottom = maxHeight - split.start + 1.dp)
        }
        val second = when {
            split == null -> full
            split.vertical -> full.absolutePadding(left = split.end + 1.dp)
            else -> full.padding(top = split.end + 1.dp)
        }
        if (split != null) {
            val separator = if (split.vertical) Modifier.absoluteOffset(x = split.start)
                .width((split.end - split.start).coerceAtLeast(1.dp)).fillMaxHeight()
            else Modifier.offset(y = split.start).height((split.end - split.start).coerceAtLeast(1.dp)).fillMaxWidth()
            Surface(separator, color = MaterialTheme.colorScheme.outlineVariant) {}
        }
        // 桌面姿态下键盘可能完全盖住下屏。移动已有输入面，保留焦点和查询内容。
        var secondaryFocused by remember { mutableStateOf(false) }
        val swap = split?.vertical == false && secondaryFocused && with(density) {
            val ime = (WindowInsets.ime.getBottom(this) - safe.getBottom(this)).coerceAtLeast(0).toDp()
            ime > 0.dp && maxHeight - split.end - ime < 160.dp
        }
        if (!detailOpen || split != null) {
            val primary = when {
                swap -> second
                split?.vertical == false -> first
                else -> first.imePadding()
            }
            val expanded = maxWidth >= 600.dp
            Box(primary) { main(expanded) }
        }
        if (detailOpen || split != null) {
            val secondary = if (swap) first else second.imePadding()
            Box(secondary.onFocusChanged { secondaryFocused = it.hasFocus }.focusGroup()) {
                if (detailOpen) detail() else companion()
            }
        }
    }
}
