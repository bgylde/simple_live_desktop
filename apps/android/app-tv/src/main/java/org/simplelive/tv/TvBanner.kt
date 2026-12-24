package org.simplelive.tv

import android.content.Context
import android.graphics.Color
import android.view.Gravity
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView

/** TV 顶部居中的应用内非抢焦提示条，替代系统白底 Toast。 */
@android.annotation.SuppressLint("ViewConstructor")
internal class TvBanner(context: Context) : FrameLayout(context) {
    private val stripe = View(context).apply {
        background = context.box(sky, 2)
    }
    private val textView: TextView = context.label("", 15, Color.WHITE, bold = true).apply {
        isSingleLine = false
        maxLines = 2
    }
    private val pill: LinearLayout = context.row().apply {
        background = context.box(0xec0f2238.toInt(), 12, panelBorder, 1)
        elevation = context.dp(24).toFloat()
        setPadding(context.dp(14), context.dp(10), context.dp(18), context.dp(10))
        addView(stripe, LinearLayout.LayoutParams(context.dp(3), context.dp(20)).apply {
            marginEnd = context.dp(10)
        })
        addView(textView, LinearLayout.LayoutParams(WRAP, WRAP))
    }
    private val hideTask = Runnable { hideAnimated() }

    init {
        isFocusable = false
        isClickable = false
        visibility = GONE
        alpha = 0f
        addView(pill, LayoutParams(WRAP, WRAP, Gravity.TOP or Gravity.CENTER_HORIZONTAL).apply {
            topMargin = context.dp(22)
            leftMargin = context.dp(120)
            rightMargin = context.dp(120)
        })
    }

    fun show(message: String, long: Boolean = false) {
        if (message.isBlank()) return
        removeCallbacks(hideTask)
        textView.text = message
        val showing = visibility == VISIBLE
        visibility = VISIBLE
        animate().cancel()
        if (!showing) {
            alpha = 0f
            translationY = -context.dp(10).toFloat()
            animate().alpha(1f).translationY(0f).setDuration(150L).start()
        } else {
            alpha = 1f
            translationY = 0f
        }
        postDelayed(hideTask, if (long) 3_600L else 2_200L)
    }

    private fun hideAnimated() {
        animate().cancel()
        animate().alpha(0f).translationY(-context.dp(8).toFloat()).setDuration(150L).withEndAction {
            visibility = GONE
        }.start()
    }

    fun stop() {
        removeCallbacks(hideTask)
        animate().cancel()
        visibility = GONE
    }
}
