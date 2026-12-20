package org.simplelive.danmaku

import okhttp3.OkHttpClient
import okhttp3.TlsVersion
import org.junit.Assert.*
import org.junit.Test
import java.net.Proxy

class DouyuTransportTest {
    @Test fun guestSocketKeepsDefaultVerificationAndDisablesFallbacks() {
        val client = DouyuTransport.client
        val allowed = client.connectionSpecs.single()
        assertTrue(allowed.isTls)
        assertEquals(listOf(TlsVersion.TLS_1_3, TlsVersion.TLS_1_2), allowed.tlsVersions)
        assertSame(OkHttpClient().hostnameVerifier, client.hostnameVerifier)
        assertFalse(client.retryOnConnectionFailure)
        assertFalse(client.followRedirects)
        assertFalse(client.followSslRedirects)
        assertEquals(Proxy.NO_PROXY, client.proxy)
        assertTrue(client.interceptors.isEmpty())
        assertTrue(client.networkInterceptors.isEmpty())
    }
}
