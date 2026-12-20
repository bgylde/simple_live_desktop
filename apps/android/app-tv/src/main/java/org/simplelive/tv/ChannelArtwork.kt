package org.simplelive.tv

import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.Shader
import android.graphics.Typeface
import android.graphics.drawable.Drawable

/** 本地演示频道以房间号生成封面，翻页、重排和回收后同一频道保持同一张图。 */
internal class ChannelArtwork(val number: Int) : Drawable() {
    private val label = number.toString().padStart(2, '0')
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
        typeface = Typeface.DEFAULT_BOLD
    }
    private var gradient: Shader? = null
    private var opacity = 255

    override fun onBoundsChange(bounds: Rect) {
        val accent = when (number % 7) {
            1 -> 0xff168cd1
            2 -> 0xff10a092
            3 -> 0xff7968d6
            4 -> 0xffda7151
            5 -> 0xffad558e
            6 -> 0xff3371ce
            else -> 0xff438789
        }
        gradient = LinearGradient(0f, 0f, bounds.width().toFloat(), bounds.height().toFloat(),
            0xff102442.toInt(), accent.toInt(), Shader.TileMode.CLAMP)
        paint.textSize = bounds.height() * .59f
    }

    override fun draw(canvas: Canvas) {
        val width = bounds.width().toFloat()
        val height = bounds.height().toFloat()
        val save = canvas.save()
        canvas.translate(bounds.left.toFloat(), bounds.top.toFloat())
        paint.style = Paint.Style.FILL
        paint.color = Color.WHITE
        paint.alpha = opacity
        paint.shader = gradient
        canvas.drawRect(0f, 0f, width, height, paint)
        paint.shader = null
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = height * .016f
        val y = height * (.28f + .18f * (number % 4))
        for (i in 0..7) {
            paint.alpha = opacity * (8 - i) / 24
            canvas.drawCircle(width * 1.05f, y, height * (.23f + .088f * i), paint)
        }
        paint.style = Paint.Style.FILL
        paint.alpha = opacity
        canvas.drawText(label, width / 2f, (height - paint.ascent() - paint.descent()) / 2f, paint)
        canvas.restoreToCount(save)
    }

    override fun setAlpha(alpha: Int) {
        opacity = alpha
        invalidateSelf()
    }

    override fun setColorFilter(colorFilter: ColorFilter?) {
        paint.colorFilter = colorFilter
        invalidateSelf()
    }

    @Deprecated("Deprecated in Android")
    override fun getOpacity() = PixelFormat.TRANSLUCENT
}
