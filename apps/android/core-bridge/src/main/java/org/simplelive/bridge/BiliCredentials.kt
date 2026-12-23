package org.simplelive.bridge

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import uniffi.simple_live_ffi.BiliLogin
import uniffi.simple_live_ffi.BiliVault
import uniffi.simple_live_ffi.SiteRequest
import java.io.DataInputStream
import java.io.File
import java.io.FileNotFoundException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** 显式操作，调用方必须使用后台线程。页面只接收验证完成的临时句柄。 */
class BiliCredentials(context: Context) {
    private val app = context.applicationContext

    fun save(request: SiteRequest) = withVault { request.biliSave(it) }
    fun restore(request: SiteRequest): BiliLogin? = withVault { request.biliRestore(it) }
    fun forget(request: SiteRequest) = withVault { request.biliForget(it) }

    private fun <T> withVault(work: (BiliVault) -> T): T {
        val vault = AndroidBiliVault(app, "simple_live_bili_v1")
        return try {
            work(vault)
        } finally {
            vault.clear()
        }
    }
}

// 站点层序列化为 8 字节账号 ID 和 1～2048 字节凭据。
internal class AndroidBiliVault(context: Context, alias: String) :
    AndroidSecretFile(context, alias, 9..2056), BiliVault

/** AndroidKeyStore 持有密钥。备份目录之外的文件仅含版本、随机 IV、密文和认证标签。 */
internal open class AndroidSecretFile(context: Context, private val alias: String, private val sizes: IntRange) {
    private val file = AtomicFile(File(context.noBackupFilesDir, alias))
    private var restored: ByteArray? = null

    private fun keyStore() = KeyStore.getInstance(PROVIDER).apply { load(null) }

    private fun key(create: Boolean): SecretKey {
        val keys = keyStore()
        val stored = keys.getKey(alias, null)
        if (stored != null) return stored as SecretKey
        check(create)
        val spec = KeyGenParameterSpec.Builder(
            alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        ).setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setRandomizedEncryptionRequired(true)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER).run {
            init(spec)
            generateKey()
        }
    }

    fun store(secret: ByteArray): Boolean = synchronized(lock) {
        try {
            require(secret.size in sizes)
            val cipher = Cipher.getInstance(TRANSFORM)
            cipher.init(Cipher.ENCRYPT_MODE, key(create = true))
            cipher.updateAAD(alias.toByteArray())
            val iv = cipher.iv
            check(iv.size == IV_SIZE)
            val sealed = cipher.doFinal(secret)
            val output = file.startWrite()
            try {
                output.write(VERSION)
                output.write(iv)
                output.write(sealed)
                file.finishWrite(output)
            } catch (e: Exception) {
                file.failWrite(output)
                throw e
            }
            true
        } catch (_: Exception) {
            false
        } finally {
            secret.fill(0)
        }
    }

    /** 空数组表示没有记录。任何读取或认证失败都返回 null，不覆盖旧文件。 */
    fun load(): ByteArray? = synchronized(lock) {
        clear()
        try {
            val stream = try {
                file.openRead()
            } catch (_: FileNotFoundException) {
                return@synchronized if (file.baseFile.exists()) null else byteArrayOf()
            }
            val envelope = stream.use {
                val size = it.channel.size()
                require(size - 1 - IV_SIZE - TAG_SIZE in sizes)
                ByteArray(size.toInt()).also { bytes -> DataInputStream(it).readFully(bytes) }
            }
            require(envelope[0].toInt() == VERSION)
            val cipher = Cipher.getInstance(TRANSFORM)
            val params = GCMParameterSpec(TAG_SIZE * 8, envelope, 1, IV_SIZE)
            cipher.init(Cipher.DECRYPT_MODE, key(create = false), params)
            cipher.updateAAD(alias.toByteArray())
            cipher.doFinal(envelope, 1 + IV_SIZE, envelope.size - 1 - IV_SIZE)
                .also { restored = it }
        } catch (_: Exception) {
            null
        }
    }

    fun remove(): Boolean = synchronized(lock) {
        clear()
        try {
            val keys = keyStore()
            if (keys.containsAlias(alias)) keys.deleteEntry(alias)
            file.delete()
            !file.baseFile.exists() && !keys.containsAlias(alias)
        } catch (_: Exception) {
            false
        }
    }

    fun clear() {
        restored?.fill(0)
        restored = null
    }

    private companion object {
        val lock = Any()
        const val VERSION = 1
        const val IV_SIZE = 12
        const val TAG_SIZE = 16
        const val PROVIDER = "AndroidKeyStore"
        const val TRANSFORM = "AES/GCM/NoPadding"
    }
}
