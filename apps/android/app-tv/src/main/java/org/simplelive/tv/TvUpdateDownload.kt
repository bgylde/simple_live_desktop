package org.simplelive.tv

import android.content.Context
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.content.pm.Signature
import android.os.Build
import androidx.core.content.pm.PackageInfoCompat
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.security.MessageDigest
import java.util.concurrent.TimeUnit
import okhttp3.Call
import okhttp3.HttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import uniffi.simple_live_ffi.TvUpdateApk

internal fun HttpUrl.isReleaseHost(): Boolean =
    isHttps && port == 443 && username.isEmpty() && password.isEmpty() &&
        host in setOf("github.com", "release-assets.githubusercontent.com",
            "objects.githubusercontent.com", "github-releases.githubusercontent.com")

private val updateClient by lazy {
    OkHttpClient.Builder()
        .followSslRedirects(false)
        .callTimeout(10, TimeUnit.MINUTES)
        .readTimeout(30, TimeUnit.SECONDS)
        .addNetworkInterceptor { chain ->
            val request = chain.request()
            if (!request.url.isReleaseHost()) throw IOException()
            val response = chain.proceed(request)
            val location = response.header("Location")
            if (response.isRedirect && location != null && request.url.resolve(location)?.isReleaseHost() != true) {
                response.close()
                throw IOException()
            }
            response
        }.build()
}

internal fun TvUpdateApk.newDownload(): Call =
    updateClient.newCall(Request.Builder().url(url).build())

/** 附件大小取自已核验的 Release，不信任重定向后响应的 Content-Length。 */
internal fun TvUpdateApk.copyVerified(input: InputStream, output: OutputStream, progress: (Int) -> Unit) {
    val expected = size.toLong()
    require(expected in 1..512L * 1024 * 1024)
    val hash = digest?.let { MessageDigest.getInstance("SHA-256") }
    val buffer = ByteArray(64 * 1024)
    var total = 0L
    var percent = -1
    while (true) {
        val count = input.read(buffer)
        if (count < 0) break
        total += count
        require(total <= expected)
        output.write(buffer, 0, count)
        hash?.update(buffer, 0, count)
        val next = (total * 100 / expected).toInt()
        if (next != percent) {
            percent = next
            progress(percent)
        }
    }
    require(total == expected)
    if (hash != null) {
        val hex = hash.digest().joinToString("") { "%02x".format(it) }
        require("sha256:$hex".equals(digest, ignoreCase = true))
    }
}

@Suppress("DEPRECATION")
private fun PackageInfo.signers(): Set<Signature> =
    if (Build.VERSION.SDK_INT >= 28) signingInfo?.apkContentsSigners.orEmpty().toSet()
    else signatures.orEmpty().toSet()

@Suppress("DEPRECATION")
internal fun Context.verifyTvApk(file: File, versionCode: Long) {
    val flags = if (Build.VERSION.SDK_INT >= 28) PackageManager.GET_SIGNING_CERTIFICATES else PackageManager.GET_SIGNATURES
    val archive = requireNotNull(packageManager.getPackageArchiveInfo(file.path, flags))
    require(archive.packageName == packageName && PackageInfoCompat.getLongVersionCode(archive) == versionCode)
    val current = packageManager.getPackageInfo(packageName, flags)
    require(versionCode > PackageInfoCompat.getLongVersionCode(current))
    val signedBy = current.signers()
    require(signedBy.isNotEmpty() && archive.signers() == signedBy)
}

internal fun Context.updateFile(versionCode: Long) = File(cacheDir, "tv-updates/$versionCode.apk")

internal fun Context.downloadTvApk(call: Call, apk: TvUpdateApk, versionCode: Long, progress: (Int) -> Unit) {
    // 临时文件不在 FileProvider 共享路径内，校验全部通过后才移入。
    val temp = File.createTempFile("tv-update-", ".apk", cacheDir)
    try {
        call.execute().use { response ->
            val body = response.body
            if (response.code != 200 || body == null) throw IOException()
            temp.outputStream().use { apk.copyVerified(body.byteStream(), it, progress) }
        }
        verifyTvApk(temp, versionCode)
        if (call.isCanceled()) return
        val target = updateFile(versionCode)
        val dir = checkNotNull(target.parentFile)
        dir.mkdirs()
        if (!temp.renameTo(target)) throw IOException()
        dir.listFiles()?.filter { it != target && it.extension == "apk" }?.forEach { it.delete() }
    } finally {
        temp.delete()
    }
}
