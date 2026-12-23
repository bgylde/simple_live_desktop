package org.simplelive.mobile

import android.content.Context
import coil.ImageLoader
import coil.decode.DataSource
import coil.decode.ImageSource
import coil.fetch.Fetcher
import coil.fetch.SourceResult
import coil.request.CachePolicy
import coil.request.ImageRequest
import coil.request.Options
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import okio.Buffer
import uniffi.simple_live_ffi.CardCover
import uniffi.simple_live_ffi.SiteRequest

/** 带时效的目录封面使用 Rust 只读句柄。普通封面仍由 Coil 按原路径加载。 */
private object CoverFetcher : Fetcher.Factory<CardCover> {
    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private val io = Dispatchers.IO.limitedParallelism(4)

    override fun create(data: CardCover, options: Options, imageLoader: ImageLoader) = Fetcher {
        val bytes = withContext(io) {
            SiteRequest().use { request ->
                suspendCancellableCoroutine<ByteArray> { result ->
                    result.invokeOnCancellation { request.cancel() }
                    result.resumeWith(runCatching { request.readCardCover(data) })
                }
            }
        }
        SourceResult(ImageSource(Buffer().write(bytes), options.context), null, DataSource.NETWORK)
    }
}

internal fun CardCover.imageRequest(context: Context): ImageRequest =
    ImageRequest.Builder(context)
        .data(this)
        .memoryCacheKey(cacheKey())
        .diskCachePolicy(CachePolicy.DISABLED)
        .fetcherFactory(CoverFetcher)
        .build()
