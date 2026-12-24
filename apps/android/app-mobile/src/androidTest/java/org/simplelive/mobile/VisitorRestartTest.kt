package org.simplelive.mobile

import android.os.Process
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.AccountStore
import uniffi.simple_live_ffi.AccountStateKind
import uniffi.simple_live_ffi.SiteRequest

/** 分两次独立的 am instrument 执行，验证 Application 冷启动后的状态，不请求任何站点。 */
@RunWith(AndroidJUnit4::class)
class VisitorRestartTest {
    @Test fun encryptedVisitorSurvivesProcessRestart() {
        val args = InstrumentationRegistry.getArguments()
        val step = args.getString("visitorRestart")
        assumeTrue(args.getString("isolatedMobile") == "true" && step in listOf("save", "restore"))
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MobileApp
        val file = app.noBackupFilesDir.resolve("simple_live_acct_v2_douyin")
        val marker = app.cacheDir.resolve("visitor-restart-test")
        if (step == "save") {
            check(!file.exists() && !marker.exists())
            assertEquals(AccountStateKind.LOGGED_OUT, AccountStore.snapshot("douyin").state)
            val input = "ttwid=synthetic-restart".toByteArray(Charsets.UTF_8)
            SiteRequest().use { req ->
                val snap = AccountStore.loginCookie(app, req, "douyin", input)
                assertEquals(AccountStateKind.AUTHENTICATED, snap.state)
                assertTrue(snap.visitorOnly)
            }
            assertTrue(input.all { it == 0.toByte() })
            assertTrue(file.isFile)
            marker.writeText("${Process.myPid()} ${file.lastModified()}")
        } else {
            val (pid, modified) = marker.readText().split(' ')
            check(pid.toInt() != Process.myPid() && file.isFile && modified.toLong() == file.lastModified())
            try {
                MobileUi().waitUntil("启动后未完成恢复核验") {
                    AccountStore.snapshot("douyin").state != AccountStateKind.VERIFYING
                }
                assertEquals(AccountStateKind.AUTHENTICATED, AccountStore.snapshot("douyin").state)
                repeat(2) {
                    SiteRequest().use { req ->
                        assertEquals(AccountStateKind.AUTHENTICATED, AccountStore.verify(app, req, "douyin").state)
                    }
                }
            } finally {
                AccountStore.signOut(app, "douyin")
                marker.delete()
            }
            assertFalse(file.exists())
            assertEquals(AccountStateKind.LOGGED_OUT, AccountStore.snapshot("douyin").state)
        }
    }
}
