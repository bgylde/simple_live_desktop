package org.simplelive.tv

import android.content.Context
import android.os.Build
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import org.junit.Assume.assumeTrue
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.LiveLibrary

/** 仅在仪器线程等待数据库回调，Android 6 没有 CompletableFuture。 */
internal fun <T> Library.awaitStorage(work: (LiveLibrary) -> T): T {
    val result = LinkedBlockingQueue<Result<T>>(1)
    run(work, failed = { result.offer(Result.failure(it)) }) { result.offer(Result.success(it)) }
    return checkNotNull(result.poll(8, TimeUnit.SECONDS)) { "等待数据库操作超时" }.getOrThrow()
}

internal fun Context.clearTestPreferences(name: String) {
    if (Build.VERSION.SDK_INT >= 24) {
        deleteSharedPreferences(name)
    } else {
        check(getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear().commit())
    }
}

/** TV 的合成样本需要单独读取视频层，截取合成窗口会把控制栏和弹幕一起算入。 */
internal fun requirePixelCopy() {
    assumeTrue("视频层取样需要 Android 7 及以上的 PixelCopy", Build.VERSION.SDK_INT >= 24)
}
