package org.simplelive.mobile

import java.io.ByteArrayInputStream
import org.junit.Assert.*
import org.junit.Test
import org.simplelive.android.JsonDocument

class SyncInputTest {
    @Test fun scannerAcceptsOnlyPrivateCanonicalIpv4AndPreservesOrder() {
        val devices = listOf("10.1.2.3", "172.16.0.1", "172.31.255.1", "192.168.6.2")
        assertEquals(devices, syncAddresses((devices + devices.first()).joinToString(";")))
        for (invalid in listOf("", "127.0.0.1", "172.15.1.1", "172.32.1.1", "169.254.1.1",
                "10.0.0.256", "10.0.0.01", "10.0.0.1:23234", "http://10.0.0.1", "device.local", "::1")) {
            assertTrue(syncAddresses(invalid).isEmpty())
            assertTrue(syncAddresses("10.1.2.3;$invalid").isEmpty())
        }
    }

    @Test fun roomCodeIsCaseInsensitiveAndNeverParsedAsAnAddress() {
        assertEquals("A0F57", syncRoomCode(" a0f57\n"))
        for (invalid in listOf("", "AB12", "123456", " A B23", "Ａ0F57", "a0\u0000b2", "10.0.0.1")) {
            assertNull(syncRoomCode(invalid))
        }
    }

    @Test fun configurationReadUsesItsOwnLimitAndClosesLateData() {
        val bytes = ByteArray(Profile.LIMIT + 2)
        assertEquals(Profile.LIMIT, JsonDocument {}.read(Profile.LIMIT) {
            ByteArrayInputStream(bytes, 0, Profile.LIMIT)
        }.size)
        var closed = false
        val oversized = object : ByteArrayInputStream(bytes) {
            override fun close() { closed = true }
        }
        assertThrows(JsonDocument.TooLarge::class.java) { JsonDocument {}.read(Profile.LIMIT) { oversized } }
        assertTrue(closed)
        assertEquals(1, oversized.available())
    }
}
