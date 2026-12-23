package org.simplelive.tv

import android.content.Context
import android.view.Gravity
import android.view.KeyEvent
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.core.view.doOnLayout
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.RecyclerView
import uniffi.simple_live_ffi.CategoryInfo

/** 左侧移动焦点即可浏览分组，只有确认右侧分区时才请求直播列表。 */
@android.annotation.SuppressLint("ViewConstructor") // 由目录提供分组和回调，仅在代码中创建。
internal class CategoryPanel(
    context: Context,
    private val groups: List<SectionGroup>,
    private val current: CategoryInfo?,
    focusTools: () -> Unit,
    private val choose: (CategoryInfo) -> Unit,
) : LinearLayout(context) {
    private val rail = context.column()
    private val title = context.label("", 18, bold = true)
    private val count = context.label("", 13, secondary)
    private val sectionsLayout = GridLayoutManager(context, 1)
    private val grid = object : TvGridView(context) {
        override fun onMeasure(widthSpec: Int, heightSpec: Int) {
            sectionsLayout.spanCount = (MeasureSpec.getSize(widthSpec) / context.dp(132)).coerceAtLeast(1)
            super.onMeasure(widthSpec, heightSpec)
        }
    }.apply {
        focusToolbar = focusTools
        layoutManager = sectionsLayout
        itemAnimator = null
        isFocusable = false
    }
    private var group = -1
    private var selection = 0

    init {
        with(context) {
            setPadding(dp(5), dp(5), dp(5), dp(14))
            if (groups.size > 1) {
                rail.setPadding(dp(6), dp(6), dp(6), dp(6))
                groups.forEachIndexed { index, section ->
                    val button = action(section.name) {
                        preview(index)
                        focusSelection()
                    }.apply {
                        gravity = Gravity.START or Gravity.CENTER_VERTICAL
                        setOnFocusChangeListener { _, active -> if (active) preview(index) }
                        setOnKeyListener { _, code, event ->
                            if (code != KeyEvent.KEYCODE_DPAD_RIGHT) false else {
                                if (event.action == KeyEvent.ACTION_DOWN) focusSelection()
                                true
                            }
                        }
                    }
                    rail.addView(button, FILL, dp(44))
                }
                addView(ScrollView(context).apply {
                    background = box(0xff101e31.toInt(), 12)
                    isFocusable = false
                    addView(rail, FILL, WRAP)
                    doOnLayout {
                        // 从直播列表返回时焦点在右栏，左栏也要露出选中的分组。
                        val active = rail.getChildAt(group)
                        scrollTo(0, active.top - (height - active.height) / 2)
                    }
                }, dp(158), FILL)
                gap(14)
            }
            addView(column().apply {
                addView(row().apply {
                    gap(6)
                    addView(title, LayoutParams(0, FILL, 1f))
                    addView(count)
                    gap(6)
                }, FILL, dp(40))
                addView(grid, LayoutParams(FILL, 0, 1f))
            }, LayoutParams(0, FILL, 1f))
            preview(groups.indexOfFirst { it.items.any(::matches) }.coerceAtLeast(0))
        }
    }

    private fun matches(item: CategoryInfo) =
        current != null && item.id == current.id && item.parentId == current.parentId

    private fun preview(index: Int) {
        if (group == index) return
        rail.getChildAt(group)?.isSelected = false
        group = index
        rail.getChildAt(group)?.isSelected = true
        val section = groups[index]
        title.text = section.name
        count.text = context.getString(R.string.tv_section_count, section.items.size)
        selection = section.items.indexOfFirst(::matches).coerceAtLeast(0)
        grid.swapAdapter(Sections(section.items), true)
        sectionsLayout.scrollToPositionWithOffset(selection, 0)
    }

    fun focusSelection() {
        val owner = rootView.findFocus()
        val expected = group
        if (sectionsLayout.findViewByPosition(selection) == null) {
            sectionsLayout.scrollToPositionWithOffset(selection, 0)
        }
        grid.doOnLayout {
            if (isShown && group == expected && rootView.findFocus() === owner) {
                sectionsLayout.findViewByPosition(selection)?.requestFocus()
            }
        }
    }

    private inner class Cell(val button: TextView) : RecyclerView.ViewHolder(button) {
        init {
            button.setOnFocusChangeListener { _, active ->
                if (active && bindingAdapterPosition >= 0) selection = bindingAdapterPosition
            }
            button.setOnKeyListener { _, code, event ->
                // 返回当前分组，避免光标跳到左侧同行的另一个分组并切走内容。
                code == KeyEvent.KEYCODE_DPAD_LEFT && event.action == KeyEvent.ACTION_DOWN &&
                    bindingAdapterPosition >= 0 && bindingAdapterPosition % sectionsLayout.spanCount == 0 &&
                    rail.getChildAt(group)?.requestFocus() == true
            }
        }
    }

    private inner class Sections(private val items: List<CategoryInfo>) : RecyclerView.Adapter<Cell>() {
        override fun getItemCount() = items.size

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int) = Cell(
            context.action("", compact = true) {}.apply {
                textSize = 15f
                setSingleLine(false)
                maxLines = 2
                val margin = context.dp(4)
                layoutParams = RecyclerView.LayoutParams(FILL, context.dp(48)).apply {
                    setMargins(margin, margin, margin, margin)
                }
            }
        )

        override fun onBindViewHolder(holder: Cell, position: Int) {
            val item = items[position]
            holder.button.apply {
                text = item.name
                isSelected = matches(item)
                setOnClickListener { choose(item) }
            }
        }
    }
}
