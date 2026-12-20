package org.simplelive.bridge

import android.Manifest
import android.app.usage.StorageStatsManager
import android.content.pm.ApplicationInfo
import android.os.Build
import android.os.Bundle
import android.os.Process
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

private fun releasePackage(name: String) =
    name == "com.xycz.simple_live_tv" || name == "com.xycz.simple_live"

private fun sizeReport(app: Long, data: Long, cache: Long): String {
    check(app > 0 && data >= 0 && cache >= 0) { "系统未返回完整的应用存储统计" }
    // dataBytes 已包含缓存。逐项报告，不重复相加。
    return "SLSIZE appBytes=$app dataBytes=$data cacheBytes=$cache"
}

/** 安装包身份和摘要由宿主脚本先行比对。只读当前用户的三项汇总值。 */
@RunWith(AndroidJUnit4::class)
class InstalledSizeDeviceTest {
    @Test
    @Suppress("DEPRECATION")
    fun measureRelease() {
        val requested = InstrumentationRegistry.getArguments().getString("sizePackage")
        assumeTrue("仅在显式指定 sizePackage 时查询", requested != null)
        val target = checkNotNull(requested)
        check(releasePackage(target)) { "只允许指定的两个正式包名" }
        check(Build.HARDWARE in setOf("ranchu", "goldfish")) { "仅限受控模拟器" }
        if (Build.VERSION.SDK_INT < 29) error("临时使用统计权限需要 Android 10 或更新版本")

        val inst = InstrumentationRegistry.getInstrumentation()
        val context = inst.targetContext
        val info = try {
            context.packageManager.getApplicationInfo(target, 0)
        } catch (_: Exception) {
            error("未安装目标包或目标包不可见")
        }
        val disallowed = ApplicationInfo.FLAG_DEBUGGABLE or ApplicationInfo.FLAG_TEST_ONLY
        check(info.packageName == target && info.uid != Process.myUid() && info.flags and disallowed == 0) {
            "需要独立安装的非调试正式包"
        }
        val service = checkNotNull(context.getSystemService(StorageStatsManager::class.java))
        val automation = checkNotNull(inst.uiAutomation) { "无法获取仪器权限管理器" }
        val stats = try {
            automation.adoptShellPermissionIdentity(Manifest.permission.PACKAGE_USAGE_STATS)
            try {
                service.queryStatsForPackage(info.storageUuid, target, Process.myUserHandle())
            } finally {
                automation.dropShellPermissionIdentity()
            }
        } catch (_: Exception) {
            error("系统未授权或无法读取应用存储统计")
        }
        val message = sizeReport(stats.appBytes, stats.dataBytes, stats.cacheBytes)
        inst.sendStatus(0, Bundle().apply { putString("stream", "\n$message\n") })
    }
}

/** 纯合成契约，不读取包信息或申请权限。 */
@RunWith(AndroidJUnit4::class)
class InstalledSizePolicyTest {
    @Test fun onlyExactReleasePackages() {
        assertTrue(releasePackage("com.xycz.simple_live_tv"))
        assertTrue(releasePackage("com.xycz.simple_live"))
        for (name in listOf("", "com.xycz.simple_live.debug", "com.xycz.simple_live_tv.test", "android")) {
            assertFalse(releasePackage(name))
        }
    }

    @Test fun unknownIsNeverReportedAsZero() {
        assertEquals("SLSIZE appBytes=4294967296 dataBytes=0 cacheBytes=0", sizeReport(4294967296L, 0, 0))
        assertTrue(runCatching { sizeReport(0, 0, 0) }.isFailure)
        assertTrue(runCatching { sizeReport(1, -1, 0) }.isFailure)
        assertTrue(runCatching { sizeReport(1, 0, -1) }.isFailure)
    }
}
