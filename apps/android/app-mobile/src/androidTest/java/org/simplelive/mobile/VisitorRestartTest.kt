package org.simplelive.mobile

import android.os.Process
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.DouyinCredentials

/** 分两次独立的 am instrument 执行，验证 Application 冷启动后的状态，不请求任何站点。 */
@RunWith(AndroidJUnit4::class)
class VisitorRestartTest {
    @Test fun encryptedVisitorSurvivesProcessRestart() {
        val args = InstrumentationRegistry.getArguments()
        val step = args.getString("visitorRestart")
        assumeTrue(args.getString("isolatedMobile") == "true" && step in listOf("save", "restore"))
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MobileApp
        val file = app.noBackupFilesDir.resolve("simple_live_douyin_visitor_v1")
        val marker = app.cacheDir.resolve("visitor-restart-test")
        if (step == "save") {
            check(!file.exists() && !marker.exists())
            assertEquals(DouyinCredentials.Status.DEFAULT, DouyinCredentials.status(app))
            val input = "synthetic-restart".toByteArray()
            DouyinCredentials.save(app, input)
            assertTrue(input.all { it == 0.toByte() })
            assertTrue(file.isFile)
            marker.writeText("${Process.myPid()} ${file.lastModified()}")
        } else {
            val (pid, modified) = marker.readText().split(' ')
            check(pid.toInt() != Process.myPid() && file.isFile && modified.toLong() == file.lastModified())
            try {
                assertEquals(DouyinCredentials.Status.CUSTOM, DouyinCredentials.status(app))
            } finally {
                DouyinCredentials.clear(app)
                marker.delete()
            }
            assertFalse(file.exists())
            assertEquals(DouyinCredentials.Status.DEFAULT, DouyinCredentials.status(app))
        }
    }
}
