package org.simplelive.danmaku

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.ceil
import kotlin.math.roundToInt

/** 布局代内只在排版线程画字。主线程只读位图，离场后交还预算，由系统回收尚在渲染队列中的纹理。 */
internal class TextRasterizer(paint: Paint, outline: Paint, @Volatile var style: DanmakuStyle?) {
    private val fill = Paint(paint)
    private val stroke = Paint(outline)
    private val bounds = Rect()
    private val padding = ceil(stroke.strokeWidth / 2f).toInt() + 1
    private val remaining = AtomicInteger(minOf(12 * 1024 * 1024, (Runtime.getRuntime().maxMemory() / 10).toInt()))

    fun render(text: String, color: Int): RasterText? {
        val current = style ?: return null
        fill.getTextBounds(text, 0, text.length, bounds)
        if (bounds.isEmpty) return null
        bounds.inset(-padding, -padding)
        val width = bounds.width()
        val height = bounds.height()
        // 超长文本和超预算条目继续直接绘制。先限制尺寸，再计算字节数。
        if (width !in 1..2048 || height !in 1..256) return null
        val bytes = width * height * 4
        if (bytes > remaining.get()) return null
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        bitmap.density = Bitmap.DENSITY_NONE
        remaining.addAndGet(-bitmap.allocationByteCount)
        fill.color = if (current.colored) color else Color.WHITE
        fill.alpha = (current.opacity * 255).roundToInt()
        stroke.alpha = fill.alpha
        val canvas = Canvas(bitmap)
        val x = -bounds.left.toFloat()
        val y = -bounds.top.toFloat()
        canvas.drawText(text, x, y, stroke)
        canvas.drawText(text, x, y, fill)
        bitmap.prepareToDraw()
        return RasterText(bitmap, x, y, fill.color, remaining)
    }
}

internal class RasterText(
    private val bitmap: Bitmap,
    private val originX: Float,
    private val originY: Float,
    val color: Int,
    private val remaining: AtomicInteger,
) {
    fun draw(canvas: Canvas, x: Float, baseline: Float, paint: Paint) {
        canvas.drawBitmap(bitmap, x - originX, baseline - originY, paint)
    }

    fun release() {
        remaining.addAndGet(bitmap.allocationByteCount)
    }
}
