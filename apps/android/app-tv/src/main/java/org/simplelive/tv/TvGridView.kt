package org.simplelive.tv

import android.content.Context
import android.view.KeyEvent
import android.view.SoundEffectConstants
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.RecyclerView

/** 直播卡片和分区都使用等高、每项占一列的纵向网格。 */
internal open class TvGridView(context: Context) : RecyclerView(context) {
    var focusToolbar: (() -> Unit)? = null

    override fun dispatchKeyEvent(event: KeyEvent?): Boolean {
        if (event == null) return false
        if (event.keyCode != KeyEvent.KEYCODE_DPAD_UP) return super.dispatchKeyEvent(event)
        if (event.action != KeyEvent.ACTION_DOWN) return true
        val layout = layoutManager as GridLayoutManager
        val cell = focusedChild ?: return true
        val position = getChildAdapterPosition(cell)
        // 列表差分更新中暂时找不到下标时，不能交给窗口去搜索网格外的焦点。
        if (position == NO_POSITION) return true
        val previous = position - layout.spanCount
        if (previous < 0) {
            // 长按到顶后，松开再按一次才能离开网格。
            if (event.repeatCount == 0) focusToolbar?.invoke()
            return true
        }

        // 快速反向或连按时，目标行可能已回收，或上一次滚动还未跟上焦点。
        // 先同步露出上一行，再按适配器下标聚焦，避免延迟回调夺走后续按键的焦点。
        stopScroll()
        val params = cell.layoutParams as LayoutParams
        val rowHeight = layout.getDecoratedMeasuredHeight(cell) + params.topMargin + params.bottomMargin
        val top = layout.getDecoratedTop(cell) - params.topMargin - paddingTop - rowHeight
        if (top < 0) scrollBy(0, top)
        val target = findViewHolderForAdapterPosition(previous)?.itemView
        if (target?.requestFocus(FOCUS_UP) == true) playSoundEffect(SoundEffectConstants.NAVIGATION_UP)
        return true
    }
}
