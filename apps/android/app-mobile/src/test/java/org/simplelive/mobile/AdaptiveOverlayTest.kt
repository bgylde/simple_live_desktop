package org.simplelive.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.simplelive.android.AdaptiveOverlay

class AdaptiveOverlayTest {
    private var started = 0
    private var stopped = 0
    private val watch = AdaptiveOverlay {
        started++
        val cancel: () -> Unit = { stopped++ }
        cancel
    }

    private fun playback(
        live: Boolean = true,
        playing: Boolean = true,
        background: Boolean = false,
        pip: Boolean = false,
        listening: Boolean = false,
        enabled: Boolean = true,
        adaptive: Boolean = true,
    ) = watch.playback(live, playing, background, pip, listening, enabled, adaptive)

    @Test fun onlyVisibleLiveVideoWithBothSwitchesOnSubscribes() {
        playback()
        assertFalse(watch.observing)
        watch.visibility(true)
        playback()
        watch.visibility(true)
        assertEquals(1, started)
        val disabled = listOf<() -> Unit>(
            { playback(live = false) },
            { playback(playing = false) },
            { playback(background = true) },
            { playback(pip = true) },
            { playback(listening = true) },
            { playback(enabled = false) },
            { playback(adaptive = false) },
        )
        for (disable in disabled) {
            disable()
            disable()
            assertFalse(watch.observing)
            assertEquals(started, stopped)
            playback()
            assertTrue(watch.observing)
        }
        watch.stop()
        assertEquals(disabled.size + 1, stopped)
    }

    @Test fun oldPlaneCannotSubscribeAgainAfterUnbinding() {
        watch.visibility(true)
        playback()
        watch.visibility(false)
        watch.visibility(false)
        assertEquals(1, stopped)
        watch.visibility(true)
        assertEquals(2, started)
        watch.stop()
        watch.stop()
        watch.visibility(false)
        watch.visibility(true)
        assertFalse(watch.observing)
        assertEquals(2, started)
        assertEquals(started, stopped)
    }
}
