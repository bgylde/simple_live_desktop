package org.simplelive.tv

import android.app.Activity
import android.content.Context
import android.text.InputFilter
import android.text.InputType
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONArray

private const val KEY_SEARCH_HISTORY = "searchHistory"
private const val MAX_SEARCH_HISTORY = 8

/** 内嵌于搜索栏目的 TV 搜索面板：自定义深色大输入框、内联校验与最近搜索词胶囊。 */
@android.annotation.SuppressLint("ViewConstructor")
internal class SearchBarPanel(
    private val host: Activity,
    private val onSubmit: (String, Boolean) -> Unit,
) : LinearLayout(host) {
    private val prefs = host.getSharedPreferences("tv", Context.MODE_PRIVATE)
    internal val input: EditText = host.styledInput("主播名、关键词或房间号").apply {
        id = View.generateViewId()
        filters = arrayOf(InputFilter.LengthFilter(256))
        isSingleLine = true
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        imeOptions = EditorInfo.IME_ACTION_SEARCH or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        showSoftInputOnFocus = false
        setOnClickListener {
            requestFocus()
            host.getSystemService(InputMethodManager::class.java)?.showSoftInput(this, 0)
        }
        setOnEditorActionListener { _, action, key ->
            when {
                action == EditorInfo.IME_ACTION_SEARCH || action == EditorInfo.IME_ACTION_DONE -> {
                    submit(direct = false)
                    true
                }
                key?.keyCode == KeyEvent.KEYCODE_ENTER -> {
                    if (key.action == KeyEvent.ACTION_UP && !key.isCanceled) submit(direct = false)
                    true
                }
                else -> false
            }
        }
    }
    private val searchBtn = host.modalButton("搜索", primary = true) { submit(direct = false) }
    private val directBtn = host.modalButton("按房间号进入") { submit(direct = true) }
    private val clearBtn = host.modalButton("清空") {
        input.setText("")
        clearError()
        input.requestFocus()
    }
    internal val errorLabel: TextView = host.label("", 13, dangerTint).apply {
        isSingleLine = false
        visibility = GONE
        setPadding(host.dp(4), host.dp(6), host.dp(4), 0)
    }
    private val historyRow = host.row()
    private val historyScroll = HorizontalScrollView(host).apply {
        isFocusable = false
        isHorizontalScrollBarEnabled = false
        addView(historyRow, WRAP, WRAP)
    }
    private val historyContainer = host.row().apply {
        setPadding(0, host.dp(8), 0, 0)
    }
    private var history: MutableList<String> = loadHistory()

    init {
        orientation = VERTICAL
        background = host.box(panelBg, 14, panelBorder, 1)
        setPadding(host.dp(14), host.dp(12), host.dp(14), host.dp(12))

        val mainRow = host.row()
        mainRow.addView(input, LayoutParams(0, WRAP, 1f))
        mainRow.gap(8)
        mainRow.addView(searchBtn)
        mainRow.gap(8)
        mainRow.addView(directBtn)
        mainRow.gap(8)
        mainRow.addView(clearBtn)
        addView(mainRow, FILL, WRAP)
        addView(errorLabel, FILL, WRAP)

        historyContainer.addView(host.label("最近搜索", 12, secondary, bold = true).apply {
            setPadding(host.dp(2), 0, host.dp(10), 0)
        })
        historyContainer.addView(historyScroll, LayoutParams(0, WRAP, 1f))
        addView(historyContainer, FILL, WRAP)
        renderHistory()
    }

    fun syncSiteAndKeyword(site: String, keyword: String) {
        input.hint = "搜索${sites[site]}主播名、关键词或房间号"
        if (input.text?.toString() != keyword) {
            input.setText(keyword)
            input.setSelection(keyword.length)
        }
        clearError()
        renderHistory()
    }

    fun focusInput(selectAll: Boolean = false) {
        input.requestFocus()
        if (selectAll && input.text.isNotEmpty()) input.selectAll()
    }

    fun clearError() {
        errorLabel.text = ""
        errorLabel.visibility = GONE
    }

    private fun showError(message: String) {
        errorLabel.text = message
        errorLabel.visibility = VISIBLE
        input.requestFocus()
    }

    fun submit(direct: Boolean) {
        val text = directoryInput(input.text.toString(), direct)
        if (text == null) {
            showError(if (direct) "请输入当前站点的房间号" else "请输入主播名或关键词")
            return
        }
        clearError()
        host.getSystemService(InputMethodManager::class.java)?.hideSoftInputFromWindow(input.windowToken, 0)
        if (!direct) saveHistory(text)
        onSubmit(text, direct)
    }

    private fun loadHistory(): MutableList<String> {
        val raw = prefs.getString(KEY_SEARCH_HISTORY, null) ?: return mutableListOf()
        return runCatching {
            val arr = JSONArray(raw)
            MutableList(arr.length()) { arr.optString(it) }
                .filter { it.isNotBlank() }
                .take(MAX_SEARCH_HISTORY)
                .toMutableList()
        }.getOrDefault(mutableListOf())
    }

    private fun persistHistory() {
        prefs.edit().putString(KEY_SEARCH_HISTORY, JSONArray(history).toString()).apply()
    }

    private fun saveHistory(term: String) {
        history.removeAll { it == term }
        history.add(0, term)
        while (history.size > MAX_SEARCH_HISTORY) history.removeAt(history.lastIndex)
        persistHistory()
        renderHistory()
    }

    private fun removeHistory(term: String) {
        history.removeAll { it == term }
        persistHistory()
        renderHistory()
    }

    private fun renderHistory() {
        historyRow.removeAllViews()
        if (history.isEmpty()) {
            historyContainer.visibility = GONE
            return
        }
        historyContainer.visibility = VISIBLE
        history.forEachIndexed { idx, term ->
            if (idx > 0) historyRow.gap(6)
            val chip = host.action(term, compact = true) {
                input.setText(term)
                input.setSelection(term.length)
                submit(direct = false)
            }.apply {
                maxWidth = host.dp(180)
                setOnLongClickListener {
                    removeHistory(term)
                    true
                }
            }
            historyRow.addView(chip)
        }
        historyRow.gap(10)
        historyRow.addView(host.action("清空历史", compact = true) {
            history.clear()
            persistHistory()
            renderHistory()
            input.requestFocus()
        }.apply { gravity = Gravity.CENTER })
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (findFocus() === input && event.keyCode in listOf(
                KeyEvent.KEYCODE_DPAD_CENTER,
                KeyEvent.KEYCODE_ENTER,
                KeyEvent.KEYCODE_NUMPAD_ENTER,
            )
        ) {
            val imeVisible = ViewCompat.getRootWindowInsets(input)?.isVisible(WindowInsetsCompat.Type.ime()) == true
            if (!imeVisible) {
                if (event.action == KeyEvent.ACTION_UP && !event.isCanceled) input.performClick()
                return true
            }
        }
        return super.dispatchKeyEvent(event)
    }
}
