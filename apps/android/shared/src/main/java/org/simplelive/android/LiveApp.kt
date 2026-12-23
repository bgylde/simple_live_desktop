package org.simplelive.android

import android.app.Application
import coil.ImageLoader
import coil.ImageLoaderFactory
import coil.memory.MemoryCache
import okhttp3.OkHttpClient
import org.simplelive.bridge.AccountStore

/** 缩略图只缓存显示尺寸的解码结果。禁止重定向绕过导入图片的域名限制。 */
open class LiveApp : Application(), ImageLoaderFactory {
    override fun onCreate() {
        super.onCreate()
        AccountStore.initialize(this)
    }

    override fun newImageLoader(): ImageLoader = ImageLoader.Builder(this)
        .memoryCache {
            MemoryCache.Builder(this)
                .maxSizeBytes(minOf(16L * 1024 * 1024, Runtime.getRuntime().maxMemory() / 8).toInt())
                .build()
        }
        .diskCache(null)
        .okHttpClient {
            OkHttpClient.Builder().followRedirects(false).followSslRedirects(false).build()
        }
        .build()
}

internal fun coverUrl(input: String): String? {
    if (input.isBlank() || input.length > 4096) return null
    val url = when {
        input.startsWith("//") -> "https:$input"
        input.startsWith("http://") -> "https://" + input.removePrefix("http://")
        else -> input
    }
    val uri = runCatching { java.net.URI(url) }.getOrNull() ?: return null
    val host = uri.host?.lowercase() ?: return null
    if (uri.scheme != "https" || uri.port !in listOf(-1, 443) || uri.userInfo != null) return null
    return url.takeIf { listOf("hdslb.com", "biliimg.com", "huya.com", "msstatic.com",
        "douyucdn.cn", "douyustatic.com", "douyu.com", "byteimg.com", "douyinpic.com",
        "douyincdn.com", "douyinstatic.com", "pstatp.com").any { host.endsWith(".$it") } }
}
