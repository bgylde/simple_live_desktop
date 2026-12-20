package org.simplelive.mobile

import android.net.Uri
import android.os.CancellationSignal
import org.simplelive.android.JsonDocument

/** 只在工作线程调用，创建流失败时由调用者释放描述符，成功后由 JsonDocument 关闭流。 */
internal fun JsonDocument.readFrom(
    app: MobileApp, uri: Uri, signal: CancellationSignal, limit: Int = JsonDocument.MAX_BYTES,
): ByteArray = read(limit) {
    val file = checkNotNull(app.contentResolver.openAssetFileDescriptor(uri, "r", signal))
    try {
        file.createInputStream()
    } catch (e: Throwable) {
        file.close()
        throw e
    }
}
