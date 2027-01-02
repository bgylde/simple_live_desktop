package org.simplelive.danmaku

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.util.LruCache
import uniffi.simple_live_ffi.ChatImage
import uniffi.simple_live_ffi.RichChatUpdate
import java.nio.ByteBuffer

class ChatEmote internal constructor(val start: Int, val end: Int, val bitmap: Bitmap)

/** 一次订阅共用位图，跨批次只复用同一资源编号。Rust 已限制首帧尺寸和批次总量。 */
internal class EmoteCache {
    private val bitmaps = LruCache<Long, Bitmap>(128)

    private fun bitmap(image: ChatImage): Bitmap? {
        bitmaps.get(image.id)?.let { return it }
        if (image.width !in 1..64 || image.height !in 1..64 || image.rgba.size != image.width * image.height * 4) return null
        val pixels = IntArray(image.width * image.height)
        val bytes = ByteBuffer.wrap(image.rgba)
        for (i in pixels.indices) {
            val rgba = bytes.int
            pixels[i] = (rgba ushr 8) or (rgba shl 24)
        }
        return Bitmap.createBitmap(pixels, image.width, image.height, Bitmap.Config.ARGB_8888).also {
            it.prepareToDraw()
            bitmaps.put(image.id, it)
        }
    }

    fun resolve(batch: RichChatUpdate, block: Boolean): Map<Int, List<ChatEmote>> {
        if (batch.decorations.isEmpty()) return emptyMap()
        val result = mutableMapOf<Int, List<ChatEmote>>()
        for (row in batch.decorations) {
            if (block && row.blockable) continue
            val text = batch.update.batch.items.getOrNull(row.index)?.text ?: continue
            var cursor = 0
            val emotes = row.spans.mapNotNull { span ->
                if (span.startUtf16 < cursor || span.endUtf16 !in (span.startUtf16 + 1)..text.length) return@mapNotNull null
                val image = batch.images.getOrNull(span.image)?.let(::bitmap) ?: return@mapNotNull null
                cursor = span.endUtf16
                ChatEmote(span.startUtf16, cursor, image)
            }
            if (emotes.isNotEmpty()) result[row.index] = emotes
        }
        return result
    }
}

/** 工作线程一次测量并固定轨迹宽度；画布只做平移和着色。 */
internal class EmoteLine(text: String, emotes: List<ChatEmote>, paint: Paint) {
    private class Word(val text: String, val x: Float)
    private class Icon(val bitmap: Bitmap, val bounds: RectF)
    private val words = ArrayList<Word>()
    private val icons = ArrayList<Icon>()
    val width: Float

    init {
        var x = 0f
        var cursor = 0
        fun append(end: Int) {
            if (end == cursor) return
            val word = overlayEmoji(text.substring(cursor, end), paint::hasGlyph)
            words.add(Word(word, x))
            x += paint.measureText(word)
        }
        val half = paint.textSize * 0.61f
        for (emote in emotes) {
            append(emote.start)
            val image = emote.bitmap
            val right = x + 2 * half * image.width / image.height
            icons.add(Icon(image, RectF(x, -half, right, half)))
            x = right
            cursor = emote.end
        }
        append(text.length)
        width = x
    }

    fun draw(canvas: Canvas, x: Float, center: Float, baseline: Float, fill: Paint, stroke: Paint?, bitmapPaint: Paint) {
        for (word in words) {
            if (stroke != null) canvas.drawText(word.text, x + word.x, baseline, stroke)
            canvas.drawText(word.text, x + word.x, baseline, fill)
        }
        canvas.save()
        canvas.translate(x, center)
        bitmapPaint.alpha = fill.alpha
        for (icon in icons) canvas.drawBitmap(icon.bitmap, null, icon.bounds, bitmapPaint)
        bitmapPaint.alpha = 255
        canvas.restore()
    }
}
