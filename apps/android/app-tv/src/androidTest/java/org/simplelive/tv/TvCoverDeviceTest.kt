package org.simplelive.tv

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.os.SystemClock
import android.view.View
import androidx.recyclerview.widget.RecyclerView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import coil.Coil
import coil.ImageLoader
import coil.ImageLoaderFactory
import coil.decode.DataSource
import coil.intercept.Interceptor
import coil.request.SuccessResult
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.RoomInfo

/** 使用真实的 RecyclerView 和 Coil，拦截器只返回本地色块，不执行网络请求。 */
@RunWith(AndroidJUnit4::class)
class TvCoverDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private lateinit var host: MainActivity
    private lateinit var grid: RecyclerView
    private lateinit var card: RoomGrid.Card
    private lateinit var loader: ImageLoader
    private val created = AtomicInteger()
    private val requests = AtomicInteger()
    private val cancelled = AtomicInteger()
    private val ready = CompletableDeferred<Unit>()

    private fun <T> ui(action: () -> T): T {
        val task = FutureTask { action() }
        inst.runOnMainSync(task)
        return task.get(5, TimeUnit.SECONDS)
    }

    private fun await(message: String, check: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + 4_000
        while (!ui(check)) {
            if (SystemClock.elapsedRealtime() >= end) fail(message)
            SystemClock.sleep(30)
        }
    }

    @Before fun launch() {
        loader = ImageLoader.Builder(inst.targetContext).components {
            add(Interceptor { chain ->
                requests.incrementAndGet()
                try {
                    ready.await()
                } finally {
                    if (!ready.isCompleted) cancelled.incrementAndGet()
                }
                val color = if (chain.request.data == "https://i0.hdslb.com/new") Color.GREEN else Color.RED
                SuccessResult(ColorDrawable(color), chain.request, DataSource.MEMORY)
            })
        }.build()
        Coil.setImageLoader(ImageLoaderFactory { created.incrementAndGet(); loader })
        host = inst.startActivitySync(Intent(inst.targetContext, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demo", "channels")) as MainActivity
        grid = ui {
            MainActivity::class.java.getDeclaredField("grid").apply { isAccessible = true }.get(host) as RecyclerView
        }
        await("频道卡片未就绪") { grid.isShown && grid.findViewHolderForAdapterPosition(0) != null }
        card = ui { grid.findViewHolderForAdapterPosition(0) as RoomGrid.Card }
    }

    @After fun close() {
        ui {
            if (::host.isInitialized) host.finish()
            ready.cancel()
            if (::loader.isInitialized) loader.shutdown()
            Coil.reset()
        }
    }

    private fun bind(cover: String, online: Long = 0) = ui {
        card.bind(RoomInfo("bilibili", "1", "本地测试", "测试", cover, "", online, true))
    }

    @Test fun blankAndRejectedCoversUseLocalIconsWithoutCreatingLoader() {
        ui {
            val first = card.picture.drawable as ChannelArtwork
            assertEquals(1, first.number)
            assertEquals("演示", card.badge.text.toString())
            card.bind(RoomInfo("local", "33", "本地频道 33", "FLV", "", "", 0, true))
            assertEquals(33, (card.picture.drawable as ChannelArtwork).number)
        }
        bind("file:///invalid")
        bind("https://i0.hdslb.com.invalid/not-an-image")
        ui {
            val image = card.picture
            val icon = (image.drawable as android.graphics.drawable.LayerDrawable).getDrawable(0).bounds
            assertTrue(icon.width() > 0 && icon.width() == icon.height())
            assertTrue(icon.width() < image.width && icon.height() < image.height)
            assertEquals(image.width / 2.0, icon.exactCenterX().toDouble(), 1.0)
            assertEquals(image.height / 2.0, icon.exactCenterY().toDouble(), 1.0)
            assertEquals("直播中", card.badge.text.toString())
            assertTrue(checkNotNull(card.badge.compoundDrawablesRelative[0]).bounds.width() > 0)
        }
        assertEquals("空封面或不受信任的封面触发了图片加载器初始化", 0, created.get())
        assertEquals(0, requests.get())
    }

    @Test fun siteMarksAndFallbacksSurviveCardReuseWithoutNetworkOrIconFonts() {
        ui {
            val cover = card.picture
            val bitmap = Bitmap.createBitmap(cover.width, cover.height, Bitmap.Config.ARGB_8888)
            val canvas = Canvas(bitmap)
            val sample = String(Character.toChars(0x1FAFF))
            for ((id, site) in sites) {
                val room = RoomInfo(id, "8", "标题 $sample", "主播 $sample", "", "", 0, true)
                card.bind(room)
                fun displayed(view: android.widget.TextView) = if (view.paint.hasGlyph(sample)) sample else "[表情]"
                assertEquals("标题 ${displayed(card.title)}", card.title.text.toString())
                assertEquals("主播 ${displayed(card.author)}", card.author.text.toString())
                assertEquals(site, card.icon.contentDescription)
                assertNotNull(card.icon.drawable)
                assertNotNull(card.badge.compoundDrawablesRelative[0])
                // 在真实 ImageView 上验证矩阵和图标内容，避免仅有正确的 LayerDrawable 边界。
                bitmap.eraseColor(Color.TRANSPARENT)
                cover.draw(canvas)
                val x = bitmap.width / 2
                val y = bitmap.height / 2
                assertTrue("$site 占位图未绘制", (-y / 2..y / 2).any {
                    Color.alpha(bitmap.getPixel(x, y + it)) > 0
                })
                assertEquals("$site 占位图被裁成满屏", 0, Color.alpha(bitmap.getPixel(0, y)))
                card.bind(room.copy(live = false))
                assertEquals(site, card.badge.text.toString())
                assertNull(card.badge.compoundDrawablesRelative[0])
            }
            bitmap.recycle()
        }
        assertEquals(0, created.get())
        assertEquals(0, requests.get())
    }

    @Test fun invisibleDirectoryCancelsFetchAndShowsOnlyLatestVisibleImage() {
        bind("https://i0.hdslb.com/old")
        await("可见封面未加载") { requests.get() == 1 }
        ui { grid.visibility = View.INVISIBLE }
        await("隐藏目录没有取消图片请求") { cancelled.get() == 1 }
        bind("//i0.hdslb.com/new")
        inst.waitForIdleSync()
        assertEquals(1, requests.get())
        ui { grid.visibility = View.VISIBLE }
        await("重新显示没有加载最新封面") { requests.get() == 2 }
        bind("//i0.hdslb.com/new", 55)
        ready.complete(Unit)
        await("显示了过期的封面") { (card.picture.drawable as? ColorDrawable)?.color == Color.GREEN }
        assertEquals("仅更新人气不应重启图片加载", 2, requests.get())
        bind("")
        assertNotNull(ui { card.picture.drawable })
        assertFalse(ui { card.picture.drawable is ColorDrawable })
    }
}
