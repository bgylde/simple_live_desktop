package org.simplelive.mobile

import android.content.Context
import androidx.compose.runtime.mutableStateOf
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONArray
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.FollowStatus
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.SiteRequest
import java.util.UUID
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

/** 使用内存数据库、私有临时偏好和合成开播状态。进入直播间的操作只记录选中的房间。 */
@RunWith(AndroidJUnit4::class)
class LibraryFlowTest {
    private val ui = MobileUi()
    private val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MobileApp
    private val file = "library-test-" + UUID.randomUUID()
    private val prefs = app.getSharedPreferences(file, Context.MODE_PRIVATE)
    private val library = Library(":memory:") { throw AssertionError("内存数据库操作失败", it) }
    private val a = RoomInfo("huya", "101", "合成一", "甲主播", "", "", 0, false)
    private val b = RoomInfo("douyu", "101", "合成二", "乙主播", "", "", 0, false)
    private val selected = AtomicReference<String>()

    @After fun close() {
        try {
            ui.close()
        } finally {
            library.close()
            app.deleteSharedPreferences(file)
        }
    }

    private fun <T> db(work: (LiveLibrary) -> T): T {
        val result = CompletableFuture<T>()
        library.run(work, { result.completeExceptionally(it) }) { result.complete(it) }
        return result.get(8, TimeUnit.SECONDS)
    }

    private fun tags() = JSONArray(db { it.exportList(Kind.TAGS) }.decodeToString())

    private fun favorites(status: (RoomInfo) -> FollowStatus = { room ->
        if (room.site == a.site) FollowStatus(true, System.currentTimeMillis() / 1000 - 3900, null, null, null)
        else FollowStatus(false, null, null, null, null)
    }) {
        db {
            it.follow(a, true)
            it.follow(b, true)
            val groups = """[{"id":"g1","tag":"甲组","userId":[]},{"id":"g2","tag":"乙组","userId":[]}]"""
            it.saveFavoriteTags(it.exportList(Kind.TAGS), groups.toByteArray())
        }
        val lookup: (SiteRequest, RoomInfo) -> FollowStatus = { _, room -> status(room) }
        ui.show {
            val feed = rememberFollowFeed(app, library, prefs, lookup)
            FavoritesScreen(app, {}, feed = feed, open = { selected.set(it.key) })
        }
        ui.waitFor("甲主播")
        ui.waitFor("乙主播")
        ui.waitFor("刷新直播状态")
    }

    @Test fun favoritesFilterAssignAndRemoveOnlyOnePlatform() {
        favorites()
        ui.waitFor("开播了1小时5分钟")
        ui.tap("直播中")
        ui.waitGone("乙主播")
        ui.tap("甲主播")
        ui.waitUntil("直播中房间选择有误") { selected.get() == a.key }
        ui.tap("未开播")
        ui.waitFor("乙主播")
        ui.waitGone("甲主播")
        ui.tap("全部")
        ui.longPress("甲主播")
        ui.waitFor("设置标签")
        ui.tap("甲组")
        ui.tap("保存")
        ui.waitUntil("标签关联有误") {
            tags().getJSONObject(0).getJSONArray("userId").optString(0) == a.memberId
        }
        ui.tap("甲组")
        ui.waitGone("乙主播")
        ui.tap("取消关注甲主播")
        ui.tap("取消")
        ui.waitGone("取消关注")
        assertTrue(db { it.followed(a.site, a.id) })
        ui.tap("取消关注甲主播")
        ui.tap("确定")
        ui.waitFor("没有符合条件的关注")
        assertFalse(db { it.followed(a.site, a.id) })
        assertTrue(db { it.followed(b.site, b.id) })
        assertEquals(0, tags().getJSONObject(0).getJSONArray("userId").length())
        ui.tap("全部")
        ui.waitFor("乙主播")
    }

    @Test fun dragRenameDeleteAndRecreateTags() {
        favorites()
        ui.tap("关注管理")
        ui.tap("标签管理")
        // 底部弹层滑入时控件已可见但坐标仍在变化，等待两只手柄在相邻几帧内稳定。
        var handle = ui.bounds("拖动甲组排序")
        var target = ui.bounds("拖动乙组排序")
        var stable = 0
        ui.waitUntil("标签手柄未稳定") {
            val next = ui.bounds("拖动甲组排序")
            val below = ui.bounds("拖动乙组排序")
            stable = if (next == handle && below == target && next.centerY() < below.centerY()) stable + 1 else 0
            handle = next
            target = below
            stable >= 3
        }
        ui.drag(handle.centerX(), handle.centerY(), target.centerX(), target.centerY() + target.height() / 4)
        ui.waitUntil("标签次序未保存") { tags().getJSONObject(0).getString("id") == "g2" }
        ui.longPress("乙组")
        ui.waitFor("修改标签")
        ui.input("甲组")
        ui.waitFor("已有同名标签")
        ui.input("改名")
        ui.tap("保存")
        ui.tap("删除改名")
        ui.tap("确定")
        ui.waitGone("删除改名")
        ui.tap("删除甲组")
        ui.tap("确定")
        ui.waitUntil("最后一组未删除") { tags().length() == 0 }
        ui.tap("添加标签")
        ui.input("新标签")
        ui.tap("保存")
        ui.waitFor("删除新标签")
        ui.tap("完成")
        ui.waitFor("关注用户")
        assertEquals("新标签", tags().getJSONObject(0).getString("tag"))
        assertEquals(2, db { it.rooms(false, 1).rooms.size })
    }

    @Test fun importRequiresConfirmationAndPreservesExistingFavorites() {
        favorites()
        fun preview() {
            ui.tap("关注管理")
            ui.tap("导入文本")
            ui.waitFor("从文本导入")
            ui.input("""[{"siteId":"huya","roomId":"777","id":"huya_777","userName":"新主播","face":"","addTime":"2026-01-01 12:00:00.100Z"}]""")
            ui.tap("预览")
            ui.waitFor("关注导入预览")
            assertFalse(db { it.followed("huya", "777") })
        }
        preview()
        ui.tap("取消")
        ui.waitFor("关注用户")
        preview()
        ui.tap("确认合并")
        ui.waitFor("新主播")
        assertEquals(3, db { it.rooms(false, 1).rooms.size })
        ui.tap("关注管理")
        ui.tap("导出文本")
        ui.waitFor("导出为文本")
        ui.tap("关闭")
        ui.waitFor("关注用户")
    }

    @Test fun rateLimitStopsQueueAndExplicitRetryCanRecover() {
        val count = AtomicInteger()
        prefs.edit().putInt("updateFollowThreadCount", 1).apply()
        favorites {
            if (count.incrementAndGet() == 1) throw LiveException.RateLimited()
            FollowStatus(true, null, null, null, null)
        }
        ui.waitFor("访问频率受限，请稍后再试")
        assertEquals(1, count.get())
        ui.tap("重试")
        ui.waitGone("访问频率受限，请稍后再试")
        ui.waitFor("刷新直播状态")
        assertEquals(3, count.get())
    }

    @Test fun switchingToRoomWhileRefreshingReusesCompletedStatusesOnly() {
        prefs.edit().putInt("updateFollowThreadCount", 1).apply()
        db { it.follow(a, true); it.follow(b, true) }
        val calls = AtomicInteger()
        val waiting = CountDownLatch(1)
        val resume = CountDownLatch(1)
        val inRoom = mutableStateOf(false)
        val lookup: (SiteRequest, RoomInfo) -> FollowStatus = { _, _ ->
            if (calls.incrementAndGet() == 2) {
                waiting.countDown()
                resume.await(20, TimeUnit.SECONDS)
            }
            FollowStatus(true, null, null, null, null)
        }
        try {
            ui.show {
                if (inRoom.value) {
                    FavoriteSwitcher(app, a, { selected.set(it.key) },
                        feed = rememberFollowFeed(app, library, prefs, lookup))
                } else {
                    FavoritesScreen(app, {}, feed = rememberFollowFeed(app, library, prefs, lookup),
                        open = { inRoom.value = true })
                }
            }
            assertTrue(waiting.await(8, TimeUnit.SECONDS))
            ui.tap("甲主播")
            ui.waitFor("正在观看")
            ui.tap("乙主播")
            ui.waitUntil("关注切台选择有误") { selected.get() == b.key }
            assertEquals(3, calls.get())
        } finally {
            resume.countDown()
        }
    }

    @Test fun historySwipeCancelDeleteAndClearDoNotAlterFavorites() {
        db {
            it.watched(a)
            it.watched(b)
            it.follow(a, true)
        }
        ui.show { HistoryScreen(app, {}, library = library, open = { selected.set(it.key) }) }
        ui.tap("甲主播")
        ui.waitUntil("历史房间选择有误") { selected.get() == a.key }
        val item = ui.bounds("甲主播")
        val offset = (120 * app.resources.displayMetrics.density).toInt()
        ui.drag(item.centerX() + offset, item.centerY(), item.left, item.centerY())
        ui.waitFor("删除记录")
        ui.tap("取消")
        ui.waitFor("观看记录")
        assertEquals(2, db { it.watchHistory(1).records.size })
        ui.longPress("甲主播")
        ui.tap("确定")
        ui.waitGone("甲主播")
        ui.waitFor("乙主播")
        assertEquals(b.site, db { it.watchHistory(1).records.single().room.site })
        ui.tap("清空")
        ui.waitFor("清空观看记录")
        ui.tap("确定")
        ui.waitFor("还没有观看记录")
        assertTrue(db { it.watchHistory(1).records.isEmpty() })
        assertTrue(db { it.followed(a.site, a.id) })
    }

    @Test fun historySearchIncludesTitlesBeyondFirstPage() {
        db { library ->
            repeat(122) { n -> library.watched(a.copy(id = n.toString(), anchor = "频道$n", title = "Search-$n-Title")) }
        }
        val beyond = db { it.watchHistory(2).records.first().room }
        ui.show { HistoryScreen(app, {}, library = library, open = { selected.set(it.key) }) }
        ui.tap("搜索历史")
        ui.input("无匹配记录")
        ui.waitFor("没有符合条件的观看记录")
        ui.input(beyond.title.lowercase())
        ui.tap(beyond.name)
        ui.waitUntil("搜索未包含第二页") { selected.get() == beyond.key }
    }

    @Test fun followSettingsSaveSwitchPresetManualAndAutomatic() {
        ui.show { FollowSettings(app, {}, prefs) }
        ui.waitFor("自动更新间隔")
        ui.tap("自动更新关注直播状态")
        ui.waitGone("自动更新间隔")
        assertFalse(prefs.getBoolean("autoUpdateFollowEnable", true))
        ui.tap("自动更新关注直播状态")
        ui.waitFor("自动更新间隔")
        assertTrue(prefs.getBoolean("autoUpdateFollowEnable", false))
        ui.tap("更新并发数")
        ui.tap("12")
        ui.waitFor("关注设置")
        assertEquals(12, prefs.getInt("updateFollowThreadCount", -1))
        ui.tap("更新并发数")
        ui.input("7")
        ui.waitFor("7")
        ui.tap("保存")
        ui.waitFor("关注设置")
        assertEquals(7, prefs.getInt("updateFollowThreadCount", -1))
        ui.tap("更新并发数")
        ui.tap("自动（$automaticFollowWorkers）")
        ui.waitFor("关注设置")
        assertEquals(0, prefs.getInt("updateFollowThreadCount", -1))
    }
}
