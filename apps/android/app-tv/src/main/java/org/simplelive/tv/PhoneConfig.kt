package org.simplelive.tv

import android.util.JsonReader
import android.util.JsonToken
import java.io.ByteArrayInputStream
import java.io.InputStream
import java.io.InputStreamReader
import java.security.MessageDigest

/** 暂存白名单结果和文件摘要。其他字段名、值、原始 JSON 均不进入预览或偏好备份。 */
internal class PhoneConfig private constructor(
    private val digest: ByteArray,
    val values: Map<PhoneOption, Int>,
    val incompatible: List<PhoneOption>,
    val skipped: Int,
) {
    fun matches(other: PhoneConfig) = digest.contentEquals(other.digest)

    companion object {
        const val LIMIT = 256 * 1024

        fun read(input: InputStream): PhoneConfig {
            val bytes = ByteArray(LIMIT + 1)
            try {
                var size = 0
                while (size <= LIMIT) {
                    val n = input.read(bytes, size, bytes.size - size)
                    if (n < 0) break
                    require(n > 0)
                    size += n
                }
                require(size in 2..LIMIT)
                val hash = MessageDigest.getInstance("SHA-256").run { update(bytes, 0, size); digest() }
                val offset = if (bytes[0] == 0xef.toByte() && bytes[1] == 0xbb.toByte() &&
                    bytes[2] == 0xbf.toByte()) 3 else 0
                val stream = ByteArrayInputStream(bytes, offset, size - offset)
                return JsonReader(InputStreamReader(stream, Charsets.UTF_8.newDecoder())).use { parse(it, hash) }
            } finally {
                bytes.fill(0)
            }
        }

        private fun parse(reader: JsonReader, hash: ByteArray): PhoneConfig {
            reader.isLenient = false
            val values = mutableMapOf<PhoneOption, Int>()
            val incompatible = mutableListOf<PhoneOption>()
            var skipped = 0
            val fields = reader.fields(64) { key ->
                when (key) {
                    "version" -> require(reader.peek() == JsonToken.NUMBER && reader.nextString() == "1")
                    "type" -> require(reader.peek() == JsonToken.STRING && reader.nextString() == "simple_live")
                    "platform" -> require(reader.peek() == JsonToken.STRING && reader.nextString() in listOf("android", "ios"))
                    "time" -> require(reader.peek() == JsonToken.NUMBER && reader.nextString().toLong() >= 0)
                    "shield" -> {
                        require(reader.peek() == JsonToken.BEGIN_OBJECT)
                        reader.skipValue()
                    }
                    "config" -> reader.fields(512) { name ->
                        val field = PhoneOption.entries.firstOrNull { it.source == name }
                        when (field) {
                            null -> {
                                skipped++
                                reader.skipValue()
                            }
                            PhoneOption.ENABLED -> {
                                require(reader.peek() == JsonToken.BOOLEAN)
                                values[field] = if (reader.nextBoolean()) 1 else 0
                            }
                            else -> {
                                require(reader.peek() == JsonToken.NUMBER)
                                val mapped = field.mapNumber(reader.nextString())
                                if (mapped == null) incompatible.add(field) else values[field] = mapped
                            }
                        }
                    }
                    else -> reader.skipValue()
                }
            }
            require(fields.containsAll(listOf("type", "version", "platform", "config", "shield")))
            require(reader.peek() == JsonToken.END_DOCUMENT)
            return PhoneConfig(hash, values, incompatible, skipped)
        }

        private fun JsonReader.fields(limit: Int, consume: (String) -> Unit): Set<String> {
            val seen = HashSet<String>()
            beginObject()
            while (hasNext()) {
                val name = nextName()
                require(seen.size < limit && seen.add(name))
                consume(name)
            }
            endObject()
            return seen
        }
    }
}
