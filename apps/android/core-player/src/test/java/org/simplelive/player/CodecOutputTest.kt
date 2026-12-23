package org.simplelive.player

import android.media.MediaCodec.INFO_OUTPUT_FORMAT_CHANGED
import android.media.MediaCodec.INFO_TRY_AGAIN_LATER
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Test

class CodecOutputTest {
    @Test fun onlyTransientAudioDequeueFailuresGetABoundedRetry() {
        val output = AudioOutputPoll()
        val transient = IllegalStateException()
        val fatal = IllegalStateException()
        var calls = 0
        fun poll(failure: IllegalStateException) = output.dequeue({
            calls++
            throw failure
        }) { it === transient }
        assertSame(fatal, assertThrows(IllegalStateException::class.java) { poll(fatal) })
        assertEquals(INFO_TRY_AGAIN_LATER, poll(transient))
        assertEquals(2, calls)
        for (index in listOf(INFO_OUTPUT_FORMAT_CHANGED, INFO_TRY_AGAIN_LATER)) {
            assertEquals(index, output.dequeue({ index }) { error("成功轮询") })
        }
        assertEquals(INFO_TRY_AGAIN_LATER, poll(transient))
        assertSame(transient, assertThrows(IllegalStateException::class.java) { poll(transient) })
        assertEquals(4, calls)
        assertEquals(0, output.dequeue({ 0 }) { error("已获得缓冲") })
        assertEquals(INFO_TRY_AGAIN_LATER, poll(transient))
    }

    @Test fun onlyActualPcmCreatesTheTrackAfterRepeatedAacFormatEvents() {
        val track = PcmTrack<Pair<Int, Int>>()
        var format = 24_000 to 1
        val prepare = { format }
        val events = listOf(INFO_OUTPUT_FORMAT_CHANGED, INFO_OUTPUT_FORMAT_CHANGED, 0).iterator()
        assertEquals(INFO_TRY_AGAIN_LATER, pollDecoderOutput(-1, events::next, track::formatChanged))
        assertNull(track.current)
        format = 48_000 to 2
        assertEquals(0, pollDecoderOutput(-1, events::next, track::formatChanged))
        assertEquals(48_000 to 2, track.forPcm(prepare))
        assertEquals(format, track.forPcm { error("PCM 部分写入时不能重建音轨") })
    }

    @Test fun implicitFirstFormatIsPreparedOnceAndLaterChangesAreRechecked() {
        val track = PcmTrack<Int>()
        assertEquals(44_100, track.forPcm { 44_100 })
        track.formatChanged()
        assertEquals(44_100, track.forPcm { checkNotNull(track.current) })
        track.formatChanged()
        assertThrows(IllegalStateException::class.java) {
            track.forPcm { check(track.current == 48_000); 48_000 }
        }
        assertEquals(44_100, track.current)
    }

    @Test fun firstFrameImmediatelyAfterFormatChangeIsReadInTheSamePump() {
        val order = mutableListOf<String>()
        val result = pollDecoderOutput(-1, {
            order.add("poll")
            if (order.size == 1) INFO_OUTPUT_FORMAT_CHANGED else 0
        }) { order.add("format") }
        assertEquals(listOf("poll", "format", "poll"), order)
        assertEquals(0, result)
    }

    @Test fun partiallyConsumedAudioAndScheduledVideoKeepTheirOutputSlot() {
        for (slot in listOf(0, 7)) {
            val result = pollDecoderOutput(slot, { error("重复读取") }) { error("覆盖待用输出") }
            assertEquals(slot, result)
        }
    }

    @Test fun absenceOfOutputDoesNotSpinEvenWithRepeatedFormatEvents() {
        for (events in 0..2) {
            var polls = 0
            var formats = 0
            val result = pollDecoderOutput(-1, {
                if (polls++ < events) INFO_OUTPUT_FORMAT_CHANGED else INFO_TRY_AGAIN_LATER
            }) { formats++ }
            assertEquals(INFO_TRY_AGAIN_LATER, result)
            assertEquals(minOf(events + 1, 2), polls)
            assertEquals(events, formats)
        }
    }
}
