package org.simplelive.tv

import android.content.res.Configuration
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.simplelive.android.webDavUsesRemote

class WebDavRemoteTest {
    @Test fun hardwareOnlyBoxUsesDirectionalNavigation() {
        // MiBOX4SE 的 UI 模式为普通界面，资源配置还带有日间标志。
        assertTrue(webDavUsesRemote(0x11) { it == "android.hardware.type.television" })
    }

    @Test fun leanbackAndTvModeRemainIndependentSignals() {
        assertTrue(webDavUsesRemote(Configuration.UI_MODE_TYPE_NORMAL) { it == "android.software.leanback" })
        assertTrue(webDavUsesRemote(Configuration.UI_MODE_TYPE_TELEVISION or Configuration.UI_MODE_NIGHT_YES) { false })
    }

    @Test fun normalTouchDeviceKeepsKeyboardOnFocus() {
        assertFalse(webDavUsesRemote(0x11) { false })
    }
}
