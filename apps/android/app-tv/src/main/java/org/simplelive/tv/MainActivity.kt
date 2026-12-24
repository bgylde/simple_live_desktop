package org.simplelive.tv

import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextClock
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.addCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.view.doOnNextLayout
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.RecyclerView
import org.simplelive.android.AppUpdates
import org.simplelive.android.Exchange
import org.simplelive.android.NoticeHost
import org.simplelive.android.UpdatePrompt
import org.simplelive.android.WebDav
import org.simplelive.android.dialogMessage
import org.simplelive.android.notice
import org.simplelive.android.openReleasePage
import org.simplelive.android.publicMessage
import org.simplelive.bridge.Library
import org.simplelive.bridge.WebDavAutoSync
import uniffi.simple_live_ffi.*
import uniffi.simple_live_ffi.Collection as Kind

class MainActivity : ComponentActivity(), NoticeHost {
    private val library by lazy { Library(filesDir.resolve("library.db").path) { notice(it.publicMessage()) } }
    internal val webDavAutoSync by lazy {
        WebDavAutoSync(this, library) { _, localChanged ->
            if (localChanged) libraryChanged(null)
            syncPanel?.refreshDavCard()
        }
    }
    internal val updates by lazy { AppUpdates(this, tv = true, BuildConfig.VERSION_CODE.toLong()) }
    private val settings by lazy { Preferences(this, library) }
    internal var directory: DirectorySource = LiveDirectory({ library }, { settings })
    internal val dialogs = TvDialogs(this)
    internal lateinit var sync: Exchange
        private set
    internal lateinit var dav: WebDav
        private set
    internal lateinit var migration: LegacyTvMigration
        private set
    internal lateinit var searchBar: SearchBarPanel
        private set
    internal lateinit var banner: TvBanner
        private set
    private lateinit var root: FrameLayout
    private lateinit var home: LinearLayout
    private lateinit var tools: LinearLayout
    private lateinit var grid: RecyclerView
    private lateinit var loadingMore: ProgressBar
    private lateinit var feedback: LinearLayout
    private lateinit var tabs: Map<Tab, View>
    private lateinit var directoryView: LinearLayout
    private lateinit var content: FrameLayout
    private var categoryPanel: CategoryPanel? = null
    private var syncPanel: SyncPanel? = null
    private var settingsPanel: SettingsPanel? = null
    private var beforeSettings: View? = null
    private var settingsCard: String? = null
    private lateinit var cards: RoomGrid
    private var tab = Tab.HOME
    private var site = sites.keys.first()
    private var keyword = ""
    private var category: CategoryInfo? = null
    private var sections: List<SectionGroup> = emptyList()
    private var feed = DirectoryFeed()
    private val pageRows get() = feed.rows
    private var appending = false
        set(value) {
            field = value
            loadingMore.visibility = if (value) View.VISIBLE else View.GONE
        }
    private var appendFailed = false
    private var appendCommit: (() -> Unit)? = null
    private var siteFilter: String? = null
    private var reloadAnchor: CardAnchor? = null
    private var filterAnchor: CardAnchor? = null
    private var page = 1
    private var selected: String? = null
    private var localChannels = false
    private var localOffset = 0
    private var revision = 0
    private var watching: WatchScreen? = null
    private var retiring: SurfaceExit? = null
    private var pendingLoad = false
    private var running = false
    private var loadOnReturn: ResumeDirectory? = null
    private var pendingMetrics: String? = null
    private val createDocument = registerForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { uri ->
        val data = pendingMetrics
        pendingMetrics = null
        if (uri?.scheme == "content" && data != null) {
            library.run({
                checkNotNull(contentResolver.openOutputStream(uri, "wt")).bufferedWriter().use { it.write(data) }
            }) { notice("已保存诊断数据") }
        }
    }

    override fun showNotice(message: String, long: Boolean) {
        if (isFinishing || isDestroyed || !::banner.isInitialized) return
        banner.show(message, long)
    }

    internal fun exportMetrics(snapshot: String) {
        // 快照只取播放器与弹幕的计数，不读取卡片、交互文本、异常或系统日志。
        if (snapshot.isBlank() || snapshot.length > 2048 || "://" in snapshot || '?' in snapshot ||
            "cookie" in snapshot.lowercase() || "authorization" in snapshot.lowercase()) {
            return notice("暂无可导出的诊断数据")
        }
        pendingMetrics = "Simple Live TV ${BuildConfig.VERSION_NAME}\n$snapshot\n"
        try {
            createDocument.launch("simple-live-tv.txt")
        } catch (_: android.content.ActivityNotFoundException) {
            pendingMetrics = null
            notice("此设备没有文档选择器，请在诊断面板查看")
        }
    }

    internal fun checkUpdates(manual: Boolean) {
        if (manual) notice("正在检查新版本…")
        updates.check(manual) { state ->
            if (isFinishing || isDestroyed) return@check
            val prompt = state.prompt
            if (prompt != null) {
                val idle = watching == null && settingsPanel == null && dialogs.visibleDialog == null
                if (manual || idle) {
                    updates.consumePrompt()
                    showUpdatePrompt(prompt)
                }
            } else if (manual) {
                val page = state.manualPage
                if (page != null) {
                    dialogs.show(
                        TvUpdateModal(
                            host = this,
                            title = "检查更新",
                            message = "${state.status}\n\n$page",
                            pageUrl = page,
                            positiveText = "打开发布页",
                            negativeText = "关闭",
                        ) {
                            if (!openReleasePage(this, page)) notice("此设备没有可打开链接的浏览器")
                        }
                    )
                } else {
                    notice(state.status ?: "检查失败，请稍后重试")
                }
            }
        }
    }

    private fun showUpdatePrompt(prompt: UpdatePrompt) {
        dialogs.show(
            TvUpdateModal(
                host = this,
                title = "发现 Simple Live 新版本 ${prompt.version}",
                message = "${prompt.dialogMessage(BuildConfig.VERSION_NAME)}\n\n${prompt.page}",
                pageUrl = prompt.page,
                positiveText = "打开发布页",
                negativeText = "稍后",
            ) {
                if (!openReleasePage(this, prompt.page)) notice("此设备没有可打开链接的浏览器")
            }
        )
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val syncUi = TvSyncDialogHost(this)
        sync = Exchange(this, library, ::libraryChanged, onWebDavUpdated = { syncPanel?.refreshDavCard() }, dialogHost = syncUi)
        dav = WebDav(
            this,
            library,
            onUploaded = { syncPanel?.refreshDavCard() },
            onChanged = { collection ->
                libraryChanged(collection)
                syncPanel?.refreshDavCard()
            },
            dialogHost = syncUi,
        )
        settings.registerConfigPicker(this)
        migration = LegacyTvMigration(this, library, changed = ::libraryChanged)
        root = FrameLayout(this)
        setContentView(root)
        home = column().apply {
            setPadding(dp(26), dp(13), dp(26), 0)
            background = GradientDrawable(GradientDrawable.Orientation.TL_BR,
                intArrayOf(0xff102842.toInt(), 0xff0b1425.toInt(), 0xff080f1b.toInt()))
        }
        root.addView(home, FILL, FILL)
        tabs = Tab.entries.associateWith { item ->
            when (item) {
                Tab.SEARCH -> iconAction(item.label, R.drawable.tv_search) { navigate(item) }
                Tab.OPTIONS -> iconAction(item.label, R.drawable.tv_settings) { openSettings() }
                else -> action(item.label) { navigate(item) }
            }
        }
        home.addView(row().apply {
            gap(5)
            addView(ImageView(context).apply { setImageResource(R.drawable.logo) }, dp(39), dp(39))
            gap(6)
            addView(label("Simple Live", 21, bold = true))
            gap(24)
            tabs.forEach { (item, view) ->
                if (item != Tab.SEARCH && item != Tab.OPTIONS) {
                    addView(view)
                    gap(6)
                }
            }
            spacer()
            addView(TextClock(context).apply {
                format12Hour = "HH:mm"
                format24Hour = "HH:mm"
                textSize = 18f
                setTextColor(secondary)
            })
            gap(16)
            addView(tabs.getValue(Tab.SEARCH), dp(38), dp(38))
            gap(8)
            addView(tabs.getValue(Tab.OPTIONS), dp(38), dp(38))
            gap(5)
        }, FILL, dp(48))
        directoryView = column()
        home.addView(directoryView, LinearLayout.LayoutParams(FILL, 0, 1f))
        tools = row()
        loadingMore = ProgressBar(this).apply {
            visibility = View.GONE
            contentDescription = "正在加载更多"
        }
        directoryView.addView(tools, FILL, dp(54))
        searchBar = SearchBarPanel(this) { value, direct ->
            if (direct) play(RoomInfo(site, value, "", "", "", "", 0, false))
            else {
                keyword = value
                load(1, enterGrid = true)
            }
        }.apply {
            visibility = View.GONE
        }
        directoryView.addView(searchBar, LinearLayout.LayoutParams(FILL, WRAP).apply {
            bottomMargin = dp(10)
        })
        feedback = column().apply { gravity = Gravity.CENTER }
        cards = RoomGrid({ play(it) }, ::options) { selected = it.key }
        grid = object : TvGridView(this) {
            // 翻页键只在连续列表中移动，普通滚动由下方监听器自动续载。
            override fun dispatchKeyEvent(event: KeyEvent?): Boolean =
                event != null && (handlePageKey(event) || super.dispatchKeyEvent(event))
        }.apply {
            focusToolbar = ::focusTools
            layoutManager = GridLayoutManager(context, 4)
            adapter = cards
            itemAnimator = null
            clipToPadding = false
            setPadding(0, dp(3), 0, dp(20))
        }
        grid.addOnScrollListener(object : RecyclerView.OnScrollListener() {
            override fun onScrolled(recyclerView: RecyclerView, dx: Int, dy: Int) {
                if (dy >= 0) checkEnd()
            }
        })
        content = FrameLayout(this).apply {
            addView(grid, FILL, FILL)
            addView(feedback, FILL, FILL)
        }
        directoryView.addView(content, LinearLayout.LayoutParams(FILL, 0, 1f))
        banner = TvBanner(this)
        root.addView(banner, FILL, FILL)
        onBackPressedDispatcher.addCallback(this) {
            when {
                watching != null -> watching?.back()
                settingsPanel != null -> leaveSettings()
                tab == Tab.CATEGORY && category != null -> browseCategories()
                tab == Tab.SEARCH && searchBar.hasFocus() -> tabs.getValue(Tab.SEARCH).requestFocus()
                syncPanel?.hasFocus() == true || categoryPanel?.hasFocus() == true || grid.hasFocus() || feedback.hasFocus() || tools.hasFocus() ->
                    tabs.getValue(tab).requestFocus()
                tab != Tab.HOME -> navigate(Tab.HOME)
                else -> finish()
            }
        }
        site = directory.site
        val sample = if (BuildConfig.DEBUG) intent.getStringExtra("demo") else null
        localChannels = sample == "channels"
        if (savedInstanceState != null) {
            restoreDirectory(savedInstanceState)
        } else if (sample in listOf("flv", "hls", "danmaku")) {
            pendingLoad = true
            play(null, sample)
        } else {
            if (sample == null) {
                updates.addListener { state ->
                    if (!isFinishing && !isDestroyed && !state.checking) {
                        val prompt = state.prompt
                        val idle = watching == null && settingsPanel == null && dialogs.visibleDialog == null
                        if (prompt != null && idle) {
                            updates.consumePrompt()
                            showUpdatePrompt(prompt)
                        }
                    }
                }
                updates.scheduleAutoCheck()
                webDavAutoSync.syncOnStart()
            }
            navigate(Tab.HOME)
        }
    }

    // 只保留目录定位信息。进程被回收后不恢复直播、计时器、收件监听或任何票据。
    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString("tab", tab.name)
        outState.putBoolean("settings", settingsPanel != null)
        outState.putInt("page", page)
        outState.putInt("localOffset", localOffset)
        outState.putString("siteFilter", siteFilter)
        if (tab == Tab.SEARCH) outState.putString("query", keyword.take(256))
        category?.let { outState.putStringArray("section", arrayOf(it.id, it.parentId, it.name, it.parentName)) }
        if (grid.hasFocus() || watching != null || reloadAnchor != null || settingsCard != null) {
            val anchor = cardAnchor()
            outState.putString("selection", anchor.key)
            outState.putInt("index", anchor.index)
            anchor.top?.let { outState.putInt("top", it) }
        }
    }

    private fun restoreDirectory(state: Bundle) {
        tab = Tab.entries.firstOrNull { it.name == state.getString("tab") && it != Tab.OPTIONS } ?: Tab.HOME
        keyword = state.getString("query").orEmpty()
        siteFilter = state.getString("siteFilter")?.takeIf { it in sites }
        localOffset = state.getInt("localOffset")
        state.getStringArray("section")?.takeIf { it.size == 4 }?.let {
            category = CategoryInfo(it[0], it[1], it[2], it[3], "")
        }
        val anchor = state.getString("selection")?.let {
            CardAnchor(it, state.getInt("index"), state.getInt("top").takeIf { state.containsKey("top") })
        }
        selectTab(tab)
        page = state.getInt("page", 1).coerceAtLeast(1)
        if (tab == Tab.SYNC) {
            openSyncTab()
        } else {
            load(page, restore = anchor != null, anchor = anchor)
        }
        if (state.getBoolean("settings")) openSettings()
    }

    private fun selectTab(item: Tab) {
        tabs.forEach { (key, view) -> view.isSelected = key == item }
        tabs.getValue(item).requestFocus()
    }

    private fun openSyncTab() {
        directory.cancel()
        revision++
        pendingLoad = false
        appending = false
        appendCommit = null
        categoryPanel?.let { content.removeView(it) }
        categoryPanel = null
        searchBar.visibility = View.GONE
        directoryView.visibility = View.GONE
        val panel = syncPanel ?: SyncPanel(this, library, dialogs).also {
            syncPanel = it
            home.addView(it, LinearLayout.LayoutParams(FILL, 0, 1f))
        }
        panel.visibility = View.VISIBLE
        if (running && settingsPanel == null && watching == null) panel.start()
    }

    private fun closeSyncTab() {
        val panel = syncPanel ?: return
        panel.stop()
        home.removeView(panel)
        syncPanel = null
        directoryView.visibility = View.VISIBLE
    }

    internal fun openSyncFromSettings() {
        if (settingsPanel != null) closeSettings(restore = false)
        navigate(Tab.SYNC)
        syncPanel?.focusPrimary()
    }

    private fun navigate(next: Tab) {
        if (settingsPanel != null) closeSettings(restore = false)
        if (next == Tab.SYNC) {
            tab = Tab.SYNC
            selectTab(Tab.SYNC)
            openSyncTab()
            return
        }
        if (syncPanel != null) closeSyncTab()
        if (tab == Tab.SEARCH && next == tab) {
            searchBar.focusInput(selectAll = keyword.isNotBlank())
            return
        }
        if (tab != next) {
            selected = null
            category = null
            siteFilter = null
        }
        tab = next
        selectTab(tab)
        if (tab == Tab.CATEGORY && category != null) browseCategories() else load(1)
    }

    private fun openSettings() {
        settingsPanel?.let { return it.focusSelection() }
        beforeSettings = currentFocus
        settingsCard = selected.takeIf { grid.hasFocus() }
        selectTab(Tab.OPTIONS)
        syncPanel?.let {
            it.stop()
            it.visibility = View.GONE
        }
        directoryView.visibility = View.GONE
        val panel = SettingsPanel(this, settings, dialogs) { play(null, it) }
        settingsPanel = panel
        home.addView(panel, LinearLayout.LayoutParams(FILL, 0, 1f))
        panel.focusSelection()
    }

    private fun leaveSettings() {
        if (settingsPanel?.back() != true) closeSettings(restore = true)
    }

    private fun closeSettings(restore: Boolean) {
        val panel = settingsPanel ?: return
        panel.cleanup()
        home.removeView(panel)
        settingsPanel = null
        if (tab == Tab.SYNC && restore) {
            syncPanel?.let {
                it.visibility = View.VISIBLE
                if (running && watching == null) it.start()
            } ?: openSyncTab()
        } else {
            directoryView.visibility = View.VISIBLE
        }
        val previous = beforeSettings
        beforeSettings = null
        val key = settingsCard
        settingsCard = null
        if (!restore) return
        selectTab(tab)
        if (tab == Tab.SYNC) return
        if (key != null) focusCard(cards.currentList.indexOfFirst { it.key == key })
        else if (previous?.isShown == true) previous.requestFocus()
        checkEnd()
    }

    private fun focusTools() {
        if (tab == Tab.SEARCH && searchBar.isShown) {
            searchBar.focusInput()
            return
        }
        val actions = (0 until tools.childCount).asSequence().map { tools.getChildAt(it) }
            .filter { it.isFocusable && it.isShown }
        (actions.firstOrNull { it.isSelected } ?: actions.firstOrNull() ?: tabs.getValue(tab)).requestFocus()
    }

    private fun updateTools() {
        val oldFocus = tools.focusedChild?.tag
        tools.removeAllViews()
        searchBar.visibility = if (tab == Tab.SEARCH) View.VISIBLE else View.GONE
        if (tab == Tab.SEARCH) searchBar.syncSiteAndKeyword(site, keyword)
        fun button(title: String, id: String = title, click: () -> Unit): TextView {
            val v = action(title, true, click)
            v.tag = id
            tools.gap(6)
            tools.addView(v)
            if (oldFocus == id) v.requestFocus()
            return v
        }
        if (localChannels && tab == Tab.HOME) {
            button("本地频道 · FLV / HLS") { focusCard(0) }
        } else if (tab == Tab.FOLLOW || tab == Tab.HISTORY) {
            tools.gap(6)
            tools.addView(label(if (tab == Tab.FOLLOW) "我的关注" else "观看历史", 17, bold = true))
            if (pageRows.isNotEmpty()) {
                val counts = pageRows.groupingBy { it.site }.eachCount()
                fun applyFilter(target: String?) {
                    if (pendingLoad) {
                        notice("正在加载")
                        return
                    }
                    if (siteFilter == target) return
                    filterAnchor = cardAnchor()
                    siteFilter = target
                    updateTools()
                    displayRows()
                }
                button("全部站点", "filter:all") { applyFilter(null) }.apply {
                    isSelected = siteFilter == null
                    contentDescription = "全部站点 · ${pageRows.size}"
                }
                sites.keys.filter { it in counts }.forEach { id ->
                    button(sites.getValue(id), "filter:$id") { applyFilter(id) }.apply {
                        isSelected = siteFilter == id
                        contentDescription = "${sites[id]} · ${counts[id]}"
                        val icon = siteIconDrawable(id, 18)
                        setCompoundDrawables(icon, null, null, null)
                        compoundDrawablePadding = dp(5)
                    }
                }
                tools.gap(12)
                tools.addView(label("长按确认可管理", 13, secondary))
            }
        } else {
            sites.forEach { (id, title) ->
                button(title) {
                    if (site != id) {
                        site = id
                        directory.site = id
                        category = null
                        sections = emptyList()
                        selected = null
                    }
                    if (tab == Tab.SEARCH) searchBar.syncSiteAndKeyword(site, keyword)
                    load(1)
                }.apply {
                    isSelected = id == site
                    val icon = siteIconDrawable(id, 20)
                    setCompoundDrawables(icon, null, null, null)
                    compoundDrawablePadding = dp(6)
                }
            }
            if (tab == Tab.CATEGORY) {
                category?.let { item ->
                    button("分区 · ${item.name}", "category", ::browseCategories).maxWidth = dp(165)
                }
            }
        }
        tools.spacer()
        tools.addView(loadingMore, dp(20), dp(20))
        val refresh = button("刷新") {
            if (localChannels && tab == Tab.HOME) localOffset = (localOffset + 1) % 32
            load(page, true)
        }
        tools.gap(6)
        // 被动更新后原来的筛选按钮可能不再存在，仍留在工具栏。
        if (!pendingLoad && oldFocus != null && !tools.hasFocus()) refresh.requestFocus()
    }

    private fun showMessage(
        text: String,
        primary: String,
        focus: Boolean,
        loading: Boolean = false,
        click: () -> Unit,
    ) {
        // 等待期间若已用方向键选择返回，失败或空结果不能把确认键的目标改成重试。
        val keepReturn = !loading && feedback.findFocus()?.tag == "return"
        feedback.removeAllViews()
        grid.visibility = View.INVISIBLE
        feedback.visibility = View.VISIBLE
        if (loading) {
            feedback.addView(ProgressBar(this), dp(26), dp(26))
            feedback.gap(12)
        }
        feedback.addView(label(text, 18, secondary), WRAP, WRAP)
        feedback.gap(18)
        val retry = action(primary, true, click)
        val back = if (tab == Tab.HOME) action("返回栏目", true) { tabs.getValue(Tab.HOME).requestFocus() }
        else action("返回推荐", true) { navigate(Tab.HOME) }
        back.tag = "return"
        feedback.addView(row().apply {
            addView(retry)
            if (!loading && tab == Tab.SEARCH && keyword.isNotBlank()) {
                gap(10)
                addView(action("换个关键词", true) { searchBar.focusInput(selectAll = true) })
            }
            gap(10)
            addView(back)
        }, WRAP, WRAP)
        if (focus) (if (keepReturn) back else retry).requestFocus()
    }

    private data class CardAnchor(
        val key: String?, val index: Int, val top: Int?, val neighbors: List<String> = emptyList(),
    )

    private data class ResumeDirectory(val anchor: CardAnchor, val passive: Boolean)

    private fun cardAnchor(): CardAnchor {
        reloadAnchor?.let { return it }
        val keys = cards.currentList.map { it.key }
        val index = keys.indexOf(selected)
        val item = if (index >= 0) grid.findViewHolderForAdapterPosition(index)?.itemView else null
        val top = item?.let { it.top - (it.layoutParams as RecyclerView.LayoutParams).topMargin - grid.paddingTop }
        val manager = grid.layoutManager as GridLayoutManager
        val visible = manager.findFirstVisibleItemPosition()..manager.findLastVisibleItemPosition()
        val neighbors = neighborKeys(keys, index, visible)
        // 筛选结果清空时，使用原来在完整列表中的邻居。
        if (siteFilter == null) return CardAnchor(selected, index, top, neighbors)
        val full = pageRows.map { it.key }
        return CardAnchor(selected, index, top, (neighbors + neighborKeys(full, full.indexOf(selected))).distinct())
    }

    private fun browseCategories() {
        val previous = category
        category = null
        selected = null
        if (sections.isEmpty()) return load(1, enterGrid = true)
        directory.cancel()
        revision++
        pendingLoad = false
        appending = false
        appendCommit = null
        page = 1
        reloadAnchor = null
        feed = DirectoryFeed()
        updateTools()
        showCategories(previous, focus = true)
    }

    private fun showCategories(previous: CategoryInfo?, focus: Boolean) {
        grid.visibility = View.GONE
        feedback.visibility = View.GONE
        val panel = CategoryPanel(this, sections, previous, ::focusTools) {
            category = it
            load(1, enterGrid = true)
        }
        categoryPanel = panel
        content.addView(panel, FILL, FILL)
        if (focus) panel.focusSelection()
    }

    private fun displayRows(done: () -> Unit = {}) {
        val epoch = revision
        val filtered = siteFilter?.let { id -> pageRows.filter { it.site == id } } ?: pageRows
        cards.submitList(filtered) {
            if (epoch != revision) return@submitList
            done()
            // 状态回填或筛选可能覆盖续载的 DiffUtil 提交，最后一次提交仍需解除续载锁。
            appendCommit?.let {
                appendCommit = null
                it()
            }
            checkEnd()
            // 开播状态的连续回填可能合并 DiffUtil 更新，在最后一次提交时再定位。
            filterAnchor?.let {
                filterAnchor = null
                focusCard(restoreIndex(filtered.map { row -> row.key }, it.key, it.index, it.neighbors))
            }
        }
    }

    /** 撤销和多表迁移可能同时影响两个栏目。后台、直播间各有自己的目录返回刷新。 */
    internal fun libraryChanged(collection: Kind?) {
        if (!running || watching != null || isFinishing || isDestroyed) return
        if (tab == Tab.SYNC) {
            val name = when (collection) {
                Kind.FAVORITES -> "关注列表"
                Kind.TAGS -> "关注标签"
                Kind.HISTORY -> "观看记录"
                Kind.KEYWORDS -> "弹幕屏蔽词"
                null -> "本地列表"
            }
            syncPanel?.note("已更新$name")
            return
        }
        val current = when (tab) {
            Tab.FOLLOW -> Kind.FAVORITES
            Tab.HISTORY -> Kind.HISTORY
            else -> return
        }
        if (collection != null && collection != current) return
        load(page, restore = true, passive = true)
    }

    private fun load(number: Int, restore: Boolean = false, enterGrid: Boolean = false,
                     anchor: CardAnchor? = if (restore) cardAnchor() else null, passive: Boolean = false) {
        directory.cancel()
        val epoch = ++revision
        val focusResult = grid.hasFocus() || feedback.hasFocus() || (restore && !passive) || enterGrid
        if (!restore) selected = null
        reloadAnchor = anchor
        filterAnchor = null
        categoryPanel?.let { content.removeView(it) }
        categoryPanel = null
        feed = DirectoryFeed()
        pendingLoad = true
        appending = false
        appendCommit = null
        appendFailed = false
        page = number
        // 先保留当前工具栏，以免加载时临时移除焦点所在的筛选按钮。
        val keepTools = passive && tools.hasFocus() && (tab == Tab.FOLLOW || tab == Tab.HISTORY)
        if (!keepTools) updateTools()
        fun retry() = load(number, restore = anchor != null, enterGrid = true, anchor = anchor)
        showMessage("正在加载", "重新加载", focusResult, loading = true, click = ::retry)
        // 请求结束前用户可能已移动到另一栏目。只有仍停留在发起位置时才主动移动焦点。
        val owner = currentFocus
        fun ownsFocus() = feedback.hasFocus() || (currentFocus === owner && (!passive || focusResult))
        val view = tab
        fun failed(error: Throwable) {
            if (revision != epoch) return
            pendingLoad = false
            if (keepTools) updateTools()
            showMessage(error.publicMessage(), "重试", ownsFocus(), click = ::retry)
        }
        fun ready(result: DirectoryPage) {
            if (revision != epoch) return
            feed.append(result)
            // 刷新和恢复时按顺序重建已浏览的区间，避免删除后旧批次与新批次错位。
            if (feed.hasMore && feed.number < number) {
                requestRooms(feed.number + 1, ::failed, ::ready)
                return
            }
            val rows = feed.rows
            page = feed.number.coerceAtLeast(1)
            if (rows.isEmpty()) {
                pendingLoad = false
                val focus = ownsFocus()
                updateTools()
                val text = when (view) {
                    Tab.FOLLOW -> "还没有关注的主播，可长按直播卡片添加"
                    Tab.HISTORY -> "开始观看后，直播间会出现在这里"
                    Tab.SEARCH -> "没有找到匹配的直播间"
                    else -> "没有找到直播间"
                }
                return showMessage(text, "重新加载", focus) { load(page, anchor != null, true, anchor) }
            }
            if (siteFilter != null && rows.none { it.site == siteFilter }) siteFilter = null
            displayRows {
                val focus = feedback.hasFocus() || focusResult && ownsFocus()
                pendingLoad = false
                reloadAnchor = null
                updateTools()
                feedback.visibility = View.GONE
                grid.visibility = View.VISIBLE
                if (!restore) grid.scrollToPosition(0)
                if (focus) {
                    val keys = cards.currentList.map { it.key }
                    // 删除末页唯一项时，相邻的卡片在上一页末尾。
                    val clamped = page < number
                    val previous = if (clamped) keys.lastIndex else anchor?.index ?: 0
                    focusCard(restoreIndex(keys, anchor?.key, previous, anchor?.neighbors.orEmpty()),
                        if (clamped) null else anchor?.top)
                }
                if (view == Tab.FOLLOW && running) queryStatus(rows, epoch)
            }
        }
        when {
            view == Tab.CATEGORY && category == null -> directory.categories(site, ::failed) { choices ->
                if (epoch != revision) return@categories
                pendingLoad = false
                sections = categoryGroups(choices)
                val focus = ownsFocus()
                if (sections.isEmpty()) {
                    showMessage("当前站点暂无分区", "重新加载", focus, click = ::retry)
                } else {
                    showCategories(null, focus && settingsPanel == null)
                }
            }
            view == Tab.SEARCH && keyword.isBlank() -> {
                pendingLoad = false
                showMessage("在上方输入主播名搜索，或直接输入房间号", "开始搜索", false) { searchBar.focusInput() }
                if (running && settingsPanel == null) searchBar.focusInput()
            }
            else -> requestRooms(1, ::failed, ::ready)
        }
    }

    private fun requestRooms(number: Int, failed: (Throwable) -> Unit, done: (DirectoryPage) -> Unit) {
        if (tab == Tab.HOME && BuildConfig.DEBUG && localChannels) {
            // 两批合成频道用于离线验证连续滚动、列表重排与焦点，绝不传给站点或数据库。
            val rows = List(32) {
                val id = (number - 1) * 32 + (it + localOffset) % 32 + 1
                val format = if (id % 2 == 0) "HLS" else "FLV"
                RoomInfo("local", id.toString(), "本地频道 $id", format, "", "", 0, true)
            }
            done(DirectoryPage(number, RoomPage(rows, number < 2)))
        } else directory.page(DirectoryQuery(tab, site, number, category, keyword), failed, done)
    }

    // 等到布局结束再判断底部。过短的首批和过滤后不足一屏的列表也需要自动补足。
    private val checkBottom = Runnable {
        if (!running || !grid.isShown || pendingLoad || appending || !feed.hasMore || appendFailed) return@Runnable
        if (grid.isLayoutRequested) {
            grid.doOnNextLayout { checkEnd() }
            return@Runnable
        }
        val manager = grid.layoutManager as GridLayoutManager
        if (cards.itemCount > 0 && manager.findLastVisibleItemPosition() == cards.itemCount - 1) appendRooms()
    }

    private fun checkEnd() {
        if (feed.hasMore && !appending && !pendingLoad && !appendFailed) {
            grid.removeCallbacks(checkBottom)
            grid.postOnAnimation(checkBottom)
        }
    }

    private fun appendRooms(jump: Boolean = false) {
        if (!running || !grid.isShown || pendingLoad || appending || !feed.hasMore) return
        val epoch = revision
        val owner = currentFocus
        appending = true
        appendFailed = false
        requestRooms(feed.number + 1, { error ->
            if (epoch != revision) return@requestRooms
            appending = false
            appendFailed = true
            notice("${error.publicMessage()}，在列表底部按下键重试")
        }) { result ->
            if (epoch != revision) return@requestRooms
            val added = feed.append(result)
            page = feed.number
            if (added.isEmpty()) {
                appending = false
                return@requestRooms
            }
            val next = added.firstOrNull { siteFilter == null || it.site == siteFilter }
            appendCommit = {
                appending = false
                if (jump && next != null && owner === currentFocus) {
                    focusCard(cards.currentList.indexOfFirst { it.key == next.key })
                }
                if (tab == Tab.FOLLOW && running) queryStatus(added, epoch)
            }
            displayRows()
        }
    }

    private fun queryStatus(rows: List<RoomInfo>, epoch: Int) {
        directory.status(rows, { if (revision == epoch) notice(it.publicMessage()) }) { updated ->
            if (revision == epoch) {
                feed.updateStatus(updated)
                displayRows()
            }
        }
    }

    private fun focusCard(position: Int, top: Int? = null) {
        if (position !in cards.currentList.indices || watching != null || grid.visibility != View.VISIBLE) return
        val epoch = revision
        val view = grid.findViewHolderForAdapterPosition(position)?.itemView
        if (view != null && top == null && !grid.isLayoutRequested) {
            view.requestFocus()
            return
        }
        val manager = grid.layoutManager as GridLayoutManager
        manager.scrollToPositionWithOffset(position, top ?: 0)
        grid.doOnNextLayout {
            if (epoch == revision && watching == null && grid.isShown) {
                grid.findViewHolderForAdapterPosition(position)?.itemView?.requestFocus()
            }
        }
    }

    private fun options(room: RoomInfo) {
        if (localChannels && room.site == "local") return play(room)
        val epoch = revision
        fun current() = epoch == revision && running && watching == null
        directory.followed(room) { followed ->
            if (!current() || !grid.hasFocus() || selected != room.key || dialogs.visibleDialog != null) return@followed
            val items = buildList {
                add(ChoiceItem("进入直播间"))
                add(ChoiceItem(if (followed) "取消关注" else "关注主播"))
                if (tab == Tab.HISTORY) add(ChoiceItem("删除此记录", danger = true))
            }
            lateinit var modal: TvChoiceModal
            modal = TvChoiceModal(
                host = this,
                title = room.name,
                subtitle = room.title.ifBlank { sites[room.site] },
                siteIcon = room.site,
                items = items,
                onSelect = { choice ->
                    modal.dismiss()
                    if (!current()) return@TvChoiceModal
                    when (choice) {
                        0 -> play(room)
                        1 -> directory.follow(room, !followed) {
                            if (!current()) return@follow
                            webDavAutoSync.scheduleAfterChange()
                            notice(if (followed) "已取消关注" else "已关注")
                            libraryChanged(Kind.FAVORITES)
                        }
                        2 -> directory.forget(room) {
                            if (!current()) return@forget
                            webDavAutoSync.scheduleAfterChange()
                            notice("已删除观看记录")
                            libraryChanged(Kind.HISTORY)
                        }
                    }
                },
            )
            dialogs.show(modal)
        }
    }

    private fun play(room: RoomInfo?, demo: String? = null) {
        if (watching != null) return
        directory.cancel()
        revision++
        appending = false
        appendCommit = null
        val previous = currentFocus
        val anchor = cardAnchor()
        val sample = if (localChannels && room?.site == "local") "channels" else demo
        home.visibility = View.INVISIBLE
        val directory = if (grid.visibility == View.VISIBLE && demo == null) cards.currentList else emptyList()
        val favoriteBatch = if (tab == Tab.FOLLOW) feed.batch(room?.key) else 1
        val screen = WatchScreen(this, library, settings, room, sample, directory, favoriteBatch) {
            val old = watching ?: return@WatchScreen
            watching = null
            old.close()
            if (Build.VERSION.SDK_INT < 28 && running && old.closingOutput) {
                retiring?.finish()
                retiring = SurfaceExit(old)
            } else root.removeView(old)
            home.visibility = View.VISIBLE
            when {
                settingsPanel != null -> {
                    settingsPanel?.focusSelection()
                    if (pendingLoad && running) load(page, true, anchor = anchor, passive = true)
                }
                !running -> loadOnReturn = ResumeDirectory(anchor, passive = false)
                pendingLoad || tab == Tab.HISTORY || tab == Tab.FOLLOW -> load(page, true, anchor = anchor)
                previous?.requestFocus() != true -> focusCard(anchor.index, anchor.top)
            }
            checkEnd()
        }
        watching = screen
        root.addView(screen, 1, FrameLayout.LayoutParams(FILL, FILL))
        screen.start()
    }

    // 旧版电视若在 MediaCodec.configure 期间拆掉 Surface，驱动可能卡在 release。
    // 从活动子视图中移除，立即交还焦点，仅在控制线程退出期间保留窗口连接。
    private inner class SurfaceExit(private val screen: WatchScreen) : Runnable {
        private val deadline = SystemClock.uptimeMillis() + 1_000

        init {
            screen.alpha = 0f
            root.startViewTransition(screen)
            root.removeView(screen)
            root.postOnAnimation(this)
        }

        override fun run() {
            if (retiring !== this) return
            if (screen.closingOutput && SystemClock.uptimeMillis() < deadline) root.postOnAnimation(this)
            else finish()
        }

        fun finish() {
            root.removeCallbacks(this)
            root.endViewTransition(screen)
            retiring = null
        }
    }

    override fun onStart() {
        super.onStart()
        running = true
        checkEnd()
        watching?.foreground()
        if (watching == null) loadOnReturn?.let { resume ->
            loadOnReturn = null
            if (tab != Tab.SYNC) {
                load(page, restore = true, anchor = resume.anchor, passive = resume.passive)
            }
        }
        if (tab == Tab.SYNC && settingsPanel == null && watching == null) syncPanel?.start()
    }

    override fun onStop() {
        running = false
        retiring?.finish()
        syncPanel?.stop()
        sync.stop()
        dav.stop()
        migration.stop()
        settings.stopConfigPreview()
        watching?.background()
        grid.removeCallbacks(checkBottom)
        directory.cancel()
        if (appending) {
            revision++
            appending = false
            appendCommit = null
        }
        if (watching == null && loadOnReturn == null && (pendingLoad || tab == Tab.FOLLOW || tab == Tab.HISTORY)) {
            revision++
            // 在栏目或工具栏待机时只更新内容。后台结束播放则使用进房前保存的卡片。
            loadOnReturn = ResumeDirectory(cardAnchor(), passive = !grid.hasFocus() && !feedback.hasFocus())
        }
        super.onStop()
    }

    override fun onDestroy() {
        revision++
        directory.cancel()
        updates.cancel()
        webDavAutoSync.stop()
        banner.stop()
        settingsPanel?.cleanup()
        syncPanel?.stop()
        dialogs.close()
        watching?.close()
        watching = null
        library.close()
        super.onDestroy()
    }

    private fun handlePageKey(event: KeyEvent): Boolean {
        if (watching != null || settingsPanel != null || !grid.isShown || pendingLoad) return false
        val direction = when (event.keyCode) {
            KeyEvent.KEYCODE_DPAD_DOWN -> {
                if (!grid.hasFocus() || !appendFailed || grid.canScrollVertically(1)) return false
                if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) appendRooms()
                return true
            }
            KeyEvent.KEYCODE_PAGE_UP -> -1
            KeyEvent.KEYCODE_PAGE_DOWN -> 1
            else -> return false
        }
        if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
            var index = feed.batch(selected) + direction
            while (index in 1..feed.number) {
                val key = feed.firstInBatch(index, siteFilter)
                if (key != null) {
                    focusCard(cards.currentList.indexOfFirst { it.key == key })
                    return true
                }
                index += direction
            }
            if (direction > 0) appendRooms(jump = true) else focusCard(0)
        }
        return true
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (handlePageKey(event)) return true
        if (watching == null && keyCode == KeyEvent.KEYCODE_MENU) {
            if (event.repeatCount == 0) {
                if (settingsPanel == null) openSettings() else leaveSettings()
            }
            return true
        }
        return super.onKeyDown(keyCode, event)
    }
}
