package org.simplelive.tv

import java.io.ByteArrayOutputStream
import okhttp3.HttpUrl.Companion.toHttpUrl
import org.junit.Assert.*
import org.junit.Test
import org.simplelive.android.UpdatePrompt
import org.simplelive.android.dialogMessage
import uniffi.simple_live_ffi.TvUpdateApk

class TvUpdateDownloadTest {
    private val apk = TvUpdateApk(
        "https://github.com/owner/repo/releases/download/1.2.3/tv.apk", 3uL,
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    )

    @Test fun acceptsOnlyHttpsReleaseHosts() {
        assertTrue(apk.url.toHttpUrl().isReleaseHost())
        assertTrue("https://release-assets.githubusercontent.com/x".toHttpUrl().isReleaseHost())
        for (url in listOf("http://github.com/x", "https://github.com:444/x", "https://user@github.com/x",
            "https://github.com.invalid/x", "https://notgithubusercontent.com/x", "https://example.org/x")) {
            assertFalse(url, url.toHttpUrl().isReleaseHost())
        }
    }

    @Test fun checksLengthAndOptionalReleaseDigestWhileStreaming() {
        val output = ByteArrayOutputStream()
        apk.copyVerified("abc".byteInputStream(), output) {}
        assertEquals("abc", output.toString("UTF-8"))
        for (data in listOf("", "ab", "abd", "abcd")) {
            assertThrows(IllegalArgumentException::class.java) {
                apk.copyVerified(data.byteInputStream(), ByteArrayOutputStream()) {}
            }
        }
        val large = ByteArray(1024 * 1024)
        val progress = mutableListOf<Int>()
        apk.copy(size = large.size.toULong(), digest = null).copyVerified(
            large.inputStream(), ByteArrayOutputStream(), progress::add
        )
        assertTrue(progress.size in 2..101)
        assertTrue(progress.zipWithNext().all { (a, b) -> a < b })
        assertEquals(100, progress.last())
    }

    @Test fun invalidDeclaredSizesAreRejectedBeforeWriting() {
        for (size in listOf(0uL, 512uL * 1024uL * 1024uL + 1uL, ULong.MAX_VALUE)) {
            val output = ByteArrayOutputStream()
            assertThrows(IllegalArgumentException::class.java) {
                apk.copy(size = size, digest = null).copyVerified("abc".byteInputStream(), output) {}
            }
            assertEquals(0, output.size())
        }
    }

    @Test fun directDownloadHintRequiresVerifiedApk() {
        val prompt = UpdatePrompt("1.2.3", 10203, "修复播放", "https://github.com/owner/repo")
        assertTrue(prompt.dialogMessage("1.0.0").contains("前往 GitHub 发布页"))
        val message = prompt.copy(apk = apk).dialogMessage("1.0.0")
        assertTrue(message.contains("系统安装界面"))
        assertTrue(message.contains(prompt.notes))
        assertFalse(message.contains("前往 GitHub 发布页"))
        assertFalse(message.contains(apk.url))
    }
}
