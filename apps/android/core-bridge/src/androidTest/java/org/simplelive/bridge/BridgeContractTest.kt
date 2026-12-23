package org.simplelive.bridge

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.OverlayConfig
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.contractSample
import uniffi.simple_live_ffi.coreApiVersion
import uniffi.simple_live_ffi.createOverlayLayout

@RunWith(AndroidJUnit4::class)
class BridgeContractTest {
    @Test fun packagedCoreVersionMatchesLoadedLibrary() {
        val assets = InstrumentationRegistry.getInstrumentation().targetContext.assets
        val metadata = assets.open("simple-live-build.json").bufferedReader().use { JSONObject(it.readText()) }
        assertEquals(1, metadata.getInt("schema"))
        assertEquals(2u, coreApiVersion())
        assertEquals(coreApiVersion().toLong(), metadata.getLong("core_api_version"))
    }

    @Test fun roomAndBatchSurviveTheNativeBoundary() {
        val sample = contractSample()
        assertEquals("huya", sample.room.site)
        assertEquals("123", sample.room.id)
        assertEquals("测试 🌅", sample.room.title)
        assertTrue(sample.room.live)
        assertEquals(listOf("Cafe\u0301", "你好 👋"), sample.items.map { it.text })
        assertEquals(0xffaabbcc.toInt(), sample.items.last().color)
        val config = OverlayConfig(960f, 540f, 20, 50, emptyList(), emptyList())
        checkNotNull(createOverlayLayout(config)).use { layout ->
            assertEquals(listOf(0, 1), layout.prepare(1, 0, sample.items))
            assertNull(layout.place(1, 0, listOf(80f)))
            assertEquals(2, layout.place(1, 0, listOf(80f, 90f))?.added?.size)
        }
    }

    @Test fun cancellationIsIdempotentAndLocal() {
        SiteRequest().use { old ->
            old.cancel()
            old.cancel()
            assertTrue(runCatching { old.recommend("huya", 1) }.exceptionOrNull() is LiveException.Cancelled)
            SiteRequest().use { fresh ->
                val error = runCatching { fresh.recommend("huya", 0) }.exceptionOrNull()
                assertTrue(error is LiveException.InvalidInput)
            }
        }
    }
}
