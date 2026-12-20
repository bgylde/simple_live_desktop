package org.simplelive.mobile

import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import kotlin.math.abs

/** 在真实窗口和系统栏内注入可复现的铰链几何，不要求设备带有厂商的折叠屏扩展。 */
@RunWith(AndroidJUnit4::class)
class AdaptiveLayoutDeviceTest {
    private val ui = MobileUi()
    private val inst = InstrumentationRegistry.getInstrumentation()

    @After fun close() = ui.close()

    @Composable private fun Pane(label: String) {
        Box(Modifier.fillMaxSize().semantics { contentDescription = label })
    }

    @Test fun detailsMoveFromBookToTabletopAndBackWithoutCrossingHinge() {
        var vertical by mutableStateOf<Boolean?>(true)
        var detail by mutableStateOf(false)
        val density = inst.targetContext.resources.displayMetrics.density
        ui.show {
            BoxWithConstraints(Modifier.fillMaxSize()) {
                val safe = WindowInsets.systemBars.union(WindowInsets.displayCutout)
                val direction = LocalLayoutDirection.current
                val d = LocalDensity.current
                val fold = when (vertical) {
                    true -> {
                        val center = with(d) { safe.getLeft(this, direction).toDp() } + maxWidth / 2
                        FoldGap(true, center - 6.dp, center + 6.dp)
                    }
                    false -> {
                        val y = with(d) { safe.getTop(this).toDp() } + maxHeight / 2
                        FoldGap(false, y, y)
                    }
                    null -> null
                }
                CompositionLocalProvider(LocalFold provides fold) {
                    AdaptiveDirectory(detail, { Pane("主面板") }, { Pane("辅助面板") }, { Pane("详情面板") })
                }
            }
        }
        val left = ui.bounds("主面板")
        val right = ui.bounds("辅助面板")
        assertTrue(right.left - left.right >= 12 * density)
        assertTrue(abs(left.width() - right.width()) <= 2)
        assertEquals(left.top, right.top)
        inst.runOnMainSync { detail = true }
        ui.waitGone("辅助面板")
        assertEquals(right, ui.bounds("详情面板"))

        inst.runOnMainSync { vertical = false }
        ui.waitUntil("未切换成上下分区") { ui.bounds("详情面板").top > left.top }
        val top = ui.bounds("主面板")
        val bottom = ui.bounds("详情面板")
        assertTrue(top.bottom <= bottom.top)
        assertTrue(abs(top.height() - bottom.height()) <= 2)
        assertEquals(top.left, bottom.left)

        inst.runOnMainSync { vertical = null }
        ui.waitUntil("展开后未恢复完整高度") { ui.bounds("详情面板").height() == left.height() }
        if (top.width() / density >= 960 && left.height() / density >= 400) {
            assertTrue(ui.bounds("主面板").right <= ui.bounds("详情面板").left)
        } else {
            ui.waitGone("主面板")
            assertEquals(top.width(), ui.bounds("详情面板").width())
        }
        inst.runOnMainSync { detail = false }
        ui.waitGone("详情面板")
        assertEquals(top.width(), ui.bounds("主面板").width())
        assertFalse(ui.has("辅助面板"))
    }
}
