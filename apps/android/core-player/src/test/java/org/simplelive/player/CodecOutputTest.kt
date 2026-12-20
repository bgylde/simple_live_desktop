package org.simplelive.player

import android.media.MediaCodec.INFO_OUTPUT_FORMAT_CHANGED
import android.media.MediaCodec.INFO_TRY_AGAIN_LATER
import org.junit.Assert.assertEquals
import org.junit.Test

class CodecOutputTest {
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
