package org.simplelive.bridge

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.biliSignedIn
import java.io.File
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class BiliCredentialsTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext

    @Test fun keystoreRoundTripAndCorruptionRemainIsolated() {
        val alias = "fixture_" + UUID.randomUUID()
        val file = File(context.noBackupFilesDir, alias)
        val vault = AndroidBiliVault(context, alias)
        // 无效账号 ID，确保恢复时进入本地拒绝分支。
        val sample = ByteArray(8) + "synthetic".toByteArray()
        try {
            assertTrue(vault.load()!!.isEmpty())
            val input = sample.copyOf()
            assertTrue(vault.store(input))
            assertTrue(input.all { it.toInt() == 0 })
            val first = file.readBytes()
            assertFalse(first.contentEquals(sample))
            val reopened = AndroidBiliVault(context, alias)
            val clear = reopened.load()!!
            assertArrayEquals(sample, clear)
            reopened.clear()
            assertTrue(clear.all { it.toInt() == 0 })
            assertTrue(vault.store(sample.copyOf()))
            assertFalse(first.contentEquals(file.readBytes()))
            SiteRequest().use { request ->
                val invalid = runCatching { request.biliRestore(vault) }.exceptionOrNull()
                assertTrue(invalid is LiveException.Storage)
                assertFalse(biliSignedIn())
                first[first.lastIndex] = (first.last().toInt() xor 1).toByte()
                file.writeBytes(first)
                assertNull(vault.load())
                request.cancel()
                val cancelled = runCatching { request.biliForget(vault) }.exceptionOrNull()
                assertTrue(cancelled is LiveException.Cancelled)
                assertTrue(file.exists())
            }
            SiteRequest().use { request ->
                request.biliForget(vault)
                assertNull(request.biliRestore(vault))
            }
            assertFalse(file.exists())
        } finally {
            vault.remove()
        }
    }
}
