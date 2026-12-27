package org.simplelive.mobile

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AccountWindowSecurityTest {
    @Test fun accountOverviewAndCookieLoginKeepWindowProtected() {
        assertTrue(shouldProtectAccountWindow(webSite = null, webQrMode = false, showingNativeQr = false))
    }

    @Test fun nonDouyinStandardWebLoginKeepsWindowProtected() {
        for (site in listOf("bilibili", "douyu", "huya")) {
            assertTrue(shouldProtectAccountWindow(webSite = site, webQrMode = false, showingNativeQr = false))
        }
    }

    @Test fun douyinWebLoginAllowsScreenshotsForSingleDeviceQrScan() {
        assertFalse(shouldProtectAccountWindow(webSite = "douyin", webQrMode = false, showingNativeQr = false))
    }

    @Test fun webQrModeAllowsScreenshotsForAllPlatforms() {
        for (site in listOf("bilibili", "douyu", "huya", "douyin")) {
            assertFalse(shouldProtectAccountWindow(webSite = site, webQrMode = true, showingNativeQr = false))
        }
    }

    @Test fun nativeQrDialogAllowsScreenshotsRegardlessOfWebState() {
        assertFalse(shouldProtectAccountWindow(webSite = null, webQrMode = false, showingNativeQr = true))
        assertFalse(shouldProtectAccountWindow(webSite = "bilibili", webQrMode = false, showingNativeQr = true))
    }
}
