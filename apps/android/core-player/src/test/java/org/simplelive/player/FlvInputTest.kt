package org.simplelive.player

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.DataReader
import androidx.media3.common.util.UnstableApi
import org.junit.Assert.*
import org.junit.Test

@OptIn(UnstableApi::class)
class FlvInputTest {
    @Test fun audioDiscoveryOnlyAdjustsTheVideoOnlyFlagOnceEvenAcrossShortReads() {
        for (flag in listOf(1, 4, 5, 9)) for (step in 1..10) {
            val original = byteArrayOf(70, 76, 86, 1, flag.toByte(), 0, 0, 0, 9, 1, 1, 1)
            val stream = original.inputStream()
            val reader = FlvHeaderReader(DataReader { dst, off, len -> stream.read(dst, off, len) })
            val dst = ByteArray(original.size + 3)
            var offset = 3
            while (offset < dst.size) offset += reader.read(dst, offset, minOf(step, dst.size - offset))
            assertEquals(flag, reader.originalFlags)
            if (flag == 1) original[4] = 5
            assertArrayEquals(original, dst.copyOfRange(3, dst.size))
        }
    }

    @Test fun samplesRemainIndependentAfterReaderAndPrefixReuse() {
        val buffer = FlvSampleBuffer()
        val payload = byteArrayOf(9, 1, 2, 3, 4, 5, 6, 7)
        buffer.append(payload, 1, 6)
        val aac = buffer.take(6)
        val prefix = byteArrayOf(0, 0, 0, 1)
        buffer.append(prefix, 0, 4)
        buffer.append(payload, 2, 5)
        val avc = buffer.take(9)
        buffer.append(payload, 0, 4)
        val small = buffer.take(4)
        payload.fill(0)
        buffer.append(payload, 0, 4)
        assertArrayEquals(byteArrayOf(1, 2, 3, 4, 5, 6), aac)
        assertArrayEquals(prefix + byteArrayOf(2, 3, 4, 5, 6), avc)
        assertArrayEquals(byteArrayOf(9, 1, 2, 3), small)
        assertArrayEquals(ByteArray(4), buffer.take(4))
    }

    @Test fun multipleNalUnitsReturnExactlyTheDeclaredBytes() {
        val buffer = FlvSampleBuffer()
        val payload = ByteArray(131_079) { it.toByte() }
        var offset = 0
        for (length in listOf(4, 13, 4, 127, 4, 130_914, 4, 9)) {
            buffer.append(payload, offset, length)
            offset += length
        }
        assertEquals(payload.size, offset)
        assertArrayEquals(payload, buffer.take(offset))
    }

    @Test fun invalidLengthsCannotExceedTheSampleLimitOrLeakToTheNextTrack() {
        val buffer = FlvSampleBuffer()
        val data = ByteArray(4 * 1024 * 1024)
        assertThrows(IllegalArgumentException::class.java) { buffer.append(data, 1, data.size) }
        assertThrows(IllegalArgumentException::class.java) { buffer.append(data, 0, -1) }
        buffer.append(data, 0, data.size)
        assertThrows(IllegalArgumentException::class.java) { buffer.append(data, 0, 1) }
        assertThrows(IllegalArgumentException::class.java) { buffer.take(data.size - 1) }
        assertArrayEquals(data, buffer.take(data.size))
    }

    @Test fun listeningDuringSampleAssemblyDiscardsTheWholeSample() {
        val buffer = FlvSampleBuffer()
        val nal = byteArrayOf(0, 0, 0, 1, 9)
        buffer.append(nal, 0, 4)
        buffer.append(nal, 4, 1, disabled = true)
        buffer.append(nal, 0, 5)
        assertNull(buffer.take(10))
        buffer.append(nal, 0, 5)
        assertArrayEquals(nal, buffer.take(5))
    }

    @Test fun ticketChunksReachRustWithoutAnotherArrayOrPartialRead() {
        val payload = byteArrayOf(1, 2, 3)
        val source = object : DataReader, FlvChunkSource {
            private var pending = true
            override fun nextChunk() = if (pending) payload.also { pending = false } else null
            override fun read(bytes: ByteArray, offset: Int, length: Int): Int = error("不应使用分段读取")
        }
        val chunks = source.flvChunks()
        assertSame(payload, chunks.nextChunk())
        assertNull(chunks.nextChunk())
    }

    @Test fun assetReaderTrimsOnlyTheLastBlockAndRejectsInvalidCounts() {
        var read = 0
        val source = DataReader { data, start, length ->
            when (read++) {
                0 -> length
                1 -> { data[start] = 7; 1 }
                else -> C.RESULT_END_OF_INPUT
            }
        }.flvChunks()
        assertEquals(FLV_CHUNK_SIZE, source.nextChunk()?.size)
        assertArrayEquals(byteArrayOf(7), source.nextChunk())
        assertNull(source.nextChunk())
        for (n in listOf(-2, 0, FLV_CHUNK_SIZE + 1)) {
            assertThrows(IllegalArgumentException::class.java) { DataReader { _, _, _ -> n }.flvChunks().nextChunk() }
        }
    }
}
