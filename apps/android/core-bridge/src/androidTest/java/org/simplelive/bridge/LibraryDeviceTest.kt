package org.simplelive.bridge

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.ZipImport
import uniffi.simple_live_ffi.contractSample
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

@RunWith(AndroidJUnit4::class)
class LibraryDeviceTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext

    @Test fun deletingLastKeywordIsUndoableButEmptyImportCannotReplaceIt() {
        LiveLibrary(":memory:").use { db ->
            val original = listOf("离线样例")
            val empty = org.json.JSONArray(emptyList<String>()).toString().toByteArray()
            db.saveKeywords(org.json.JSONArray(original).toString().toByteArray())
            val preview = db.preview(Kind.KEYWORDS, empty)
            assertNull(preview.overlayRemovals)
            preview.plan.use { plan ->
                val error = runCatching { plan.prepareReplacement().close() }.exceptionOrNull()
                assertTrue(error is LiveException.InvalidInput)
            }
            assertEquals(original, db.keywords())
            db.saveKeywords(empty)
            assertTrue(db.keywords().isEmpty())
            db.saveKeywords(empty)
            assertEquals(1, db.undo())
            assertEquals(original, db.keywords())
            assertEquals(0, db.undo())
        }
    }

    @Test fun webDavRejectsUnsafeAddressesAndLocalBackupRoundTripsOffline() {
        val path = File.createTempFile("dav", ".db", context.cacheDir)
        check(path.delete())
        try {
            LiveLibrary(path.path).use { db ->
                SiteRequest().use { request ->
                    val rejected = runCatching {
                        request.davPreview(db, "http://invalid.example/data.json", "", byteArrayOf(), Kind.KEYWORDS)
                    }.exceptionOrNull()
                    assertTrue(rejected is LiveException.InvalidInput)
                    request.cancel()
                    val cancelled = runCatching {
                        request.davPreview(db, "https://invalid.example/", "", byteArrayOf(), null)
                    }.exceptionOrNull()
                    assertTrue(cancelled is LiveException.Cancelled)
                }
                db.saveKeywords("""["离线样例"]""".toByteArray())
                ZipImport().use { input ->
                    db.listBackup().use { output ->
                        while (true) {
                            val chunk = output.readChunk()
                            if (chunk.isEmpty()) break
                            assertTrue(chunk.size <= 64 * 1024)
                            input.append(chunk)
                        }
                    }
                    assertTrue(input.finish().contains(Kind.KEYWORDS))
                    val preview = input.preview(db, Kind.KEYWORDS)
                    preview.plan.use {
                        assertEquals(0, preview.added)
                        assertEquals(1, preview.skipped)
                    }
                }
            }
        } finally {
            path.delete()
        }
    }

    @Test fun zipOnlyAppliesTheSelectedListAfterPreview() {
        val bytes = ByteArrayOutputStream()
        ZipOutputStream(bytes).use { zip ->
            fun entry(name: String, data: String) {
                zip.putNextEntry(ZipEntry(name))
                zip.write(data.toByteArray())
                zip.closeEntry()
            }
            entry("SimpleLive_follows.json", """{"data":[]}""")
            entry("SimpleLive_Tags.json", """{"data":[{"id":"t1","tag":"分组","userId":[]}]}""")
            entry("SimpleLive_blocked_word.json", """{"data":["合成词","🎵"]}""")
            entry("SimpleLive_Settings.json", "ignored")
            entry("SimpleLive_bilibili_account.json", "ignored")
        }
        val path = File.createTempFile("backup", ".db", context.cacheDir)
        check(path.delete())
        try {
            LiveLibrary(path.path).use { db ->
                val data = bytes.toByteArray()
                fun preview() = ZipImport().use { archive ->
                    archive.append(data.copyOfRange(0, 5))
                    archive.append(data.copyOfRange(5, data.size))
                    assertEquals(listOf(Kind.FAVORITES, Kind.TAGS, Kind.KEYWORDS), archive.finish())
                    archive.preview(db, Kind.KEYWORDS)
                }
                val summary = preview()
                assertTrue(db.keywords().isEmpty())
                summary.plan.use { db.merge(it) }
                assertEquals(listOf("合成词", "🎵"), db.keywords())
                assertArrayEquals("[]".toByteArray(), db.exportList(Kind.TAGS))
                val repeat = preview()
                repeat.plan.use {
                    assertEquals(0, repeat.added)
                    assertEquals(2, repeat.unchanged)
                    assertEquals(0, repeat.duplicates)
                    assertTrue(repeat.canMerge)
                    assertFalse(repeat.hasMergeChanges)
                    assertFalse(repeat.hasOverlayChanges)
                    assertEquals(0, db.merge(it))
                }
                assertTrue(db.undo() > 0)
                assertTrue(db.keywords().isEmpty())
                ZipImport().use { archive ->
                    archive.append(byteArrayOf(1, 2, 3))
                    assertTrue(runCatching { archive.finish() }.exceptionOrNull() is LiveException.Malformed)
                }
            }
        } finally {
            path.delete()
        }
    }

    @Test fun previewDistinguishesSkippedRowsAndOfflineShareLinks() {
        LiveLibrary(":memory:").use { db ->
            val items = """[
                {"siteId":"虎牙直播","roomId":"https://www.huya.com/123?x=example"},
                {"siteId":"bilibili","roomId":"https://b23.tv/Test123"},
                {"siteId":"huya","roomId":"123"},
                {},
                {"siteId":"other","roomId":"456"}
            ]"""
            val preview = db.preview(Kind.FAVORITES, items.toByteArray())
            preview.plan.use {
                assertEquals(1, preview.added)
                assertEquals(4, preview.skipped)
                assertEquals(1, preview.normalized)
                assertEquals(1, preview.duplicates)
                assertEquals(1, preview.invalid)
                assertEquals(2, preview.unsupported)
                assertEquals(listOf(2, 5), preview.reviewRows)
                assertTrue(preview.hasMergeChanges)
                assertNull(preview.overlayRemovals)
                assertTrue(db.rooms(false, 1).rooms.isEmpty())
                assertEquals(1, db.merge(it))
            }
            val row = db.rooms(false, 1).rooms.single()
            assertEquals("huya", row.site)
            assertEquals("123", row.id)
            assertFalse(db.exportList(Kind.FAVORITES).decodeToString().contains("https://"))
        }
    }

    @Test fun olderHistoryOnlyChangesOnOverlayAndLocalTimeCountsExcludeBadDates() {
        LiveLibrary(":memory:").use { db ->
            fun row(id: Int, time: String) =
                """{"siteId":"huya","id":"huya_$id","roomId":"$id","updateTime":"$time"}"""
            fun preview(items: String) = db.preview(Kind.HISTORY, "[$items]".toByteArray())
            val current = row(1, "2025-02-03T04:55:00.000001Z")
            val local = row(2, "2025-02-03 12:45:00.1")
            val invalid = row(3, "2025-02-30 12:45:00.1")
            val mixed = preview("$current,$local,$invalid")
            mixed.plan.use {
                assertEquals(2, mixed.added)
                assertEquals(1, mixed.localTimes)
                assertEquals(1, mixed.invalid)
            }
            preview(current).plan.use { assertEquals(1, db.merge(it)) }
            val older = preview(row(1, "2025-02-03T12:55:00+08:00"))
            older.plan.use {
                assertEquals(1, older.conflicts)
                assertEquals(0, older.mergeUpdates)
                assertEquals(0, older.localTimes)
                assertTrue(older.canMerge)
                assertFalse(older.hasMergeChanges)
                assertTrue(older.hasOverlayChanges)
                assertEquals(0, db.merge(it))
            }
            assertEquals(1, db.undo())
            assertTrue(db.rooms(true, 1).rooms.isEmpty())
        }
    }

    @Test fun mergingFavoritesKeepsLocalTimeAndRejectsStaleNoOp() {
        LiveLibrary(":memory:").use { db ->
            fun preview(name: String, year: Int) = db.preview(Kind.FAVORITES, """[
                {"siteId":"huya","id":"huya_123","roomId":"123","userName":"$name","face":"",
                 "addTime":"$year-01-18T12:00:00Z"}
            ]""".toByteArray())
            fun exported() = db.exportList(Kind.FAVORITES).decodeToString()
            preview("甲", 2026).plan.use { assertEquals(1, db.merge(it)) }
            val stale = preview("甲", 2026)
            stale.plan.use { previous ->
                assertFalse(stale.hasMergeChanges)
                val changed = preview("乙", 2025)
                changed.plan.use {
                    assertEquals(1, changed.mergeUpdates)
                    assertEquals(1, changed.conflicts)
                    assertTrue(changed.hasMergeChanges)
                    assertEquals(1, db.merge(it))
                }
                assertTrue(runCatching { db.merge(previous) }.exceptionOrNull() is LiveException.Storage)
            }
            val merged = exported()
            assertTrue(merged.contains("乙") && merged.contains("2026-01-18T12:00:00Z"))
            val timeOnly = preview("乙", 2025)
            timeOnly.plan.use { plan ->
                assertEquals(1, timeOnly.conflicts)
                assertEquals(0, timeOnly.mergeUpdates)
                assertFalse(timeOnly.hasMergeChanges)
                assertTrue(timeOnly.hasOverlayChanges)
                assertEquals(0, timeOnly.overlayRemovals)
                plan.prepareReplacement().use { assertEquals(1, db.replace(it)) }
            }
            assertTrue(exported().contains("2025-01-18T12:00:00Z"))
            val repeat = preview("乙", 2025)
            repeat.plan.use { plan ->
                assertFalse(repeat.hasOverlayChanges)
                plan.prepareReplacement().use { assertEquals(0, db.replace(it)) }
            }
            assertEquals(1, db.undo())
            assertEquals(merged, exported())
        }
    }

    @Test fun replacementRequiresSecondConfirmationAndUndoSurvivesRestart() {
        val path = File.createTempFile("exchange", ".db", context.cacheDir)
        check(path.delete())
        val incoming = """["新词","🌅"]""".toByteArray()
        try {
            LiveLibrary(path.path).use { db ->
                db.saveKeywords("""["本地"]""".toByteArray())
                val preview = db.preview(Kind.KEYWORDS, incoming)
                assertNull(preview.sourceIp)
                assertFalse(preview.requestedOverlay)
                assertEquals(1, preview.overlayRemovals)
                preview.plan.use { it.prepareReplacement().close() }
                assertEquals(listOf("本地"), db.keywords())
                val malformed = """[{"siteId":"huya","roomId":"123"},{}]""".toByteArray()
                val incomplete = db.preview(Kind.FAVORITES, malformed)
                assertNull(incomplete.overlayRemovals)
                incomplete.plan.use { plan ->
                    val error = runCatching { plan.prepareReplacement().close() }.exceptionOrNull()
                    assertTrue(error is LiveException.InvalidInput)
                }
                val replacement = db.preview(Kind.KEYWORDS, incoming).plan.use { it.prepareReplacement() }
                replacement.use {
                    db.replace(it)
                    assertEquals(listOf("新词", "🌅"), db.keywords())
                    val repeated = runCatching { db.replace(it) }.exceptionOrNull()
                    assertTrue(repeated is LiveException.Expired)
                }
            }
            LiveLibrary(path.path).use { db ->
                assertTrue(db.undo() > 0)
                assertEquals(listOf("本地"), db.keywords())
                assertEquals(0, db.undo())
            }
        } finally {
            path.delete()
        }
    }

    @Test fun databaseSymlinksInsideSandboxRemainForbidden() {
        val path = File.createTempFile("library", ".db", context.cacheDir)
        check(path.delete())
        val link = File(path.path + ".link")
        val directory = File(path.path + ".dir")
        try {
            LiveLibrary(path.path).close()
            android.system.Os.symlink(path.path, link.path)
            android.system.Os.symlink(context.cacheDir.path, directory.path)
            for (alias in listOf(link, File(directory, path.name))) {
                val error = runCatching { LiveLibrary(alias.path).close() }.exceptionOrNull()
                assertTrue(error is LiveException.Storage)
            }
        } finally {
            directory.delete()
            link.delete()
            path.delete()
        }
    }

    @Test fun sqliteSurvivesReopenAndImportRequiresConfirmation() {
        val path = File.createTempFile("library", ".db", context.cacheDir)
        check(path.delete())
        val row = contractSample().room
        try {
            LiveLibrary(path.path).use {
                it.follow(row, true)
                it.watched(row)
                it.saveKeywords("""["测试","测试","🌅"]""".toByteArray())
                assertEquals(listOf("测试", "🌅"), it.keywords())
            }
            LiveLibrary(path.path).use { db ->
                assertTrue(db.followed(row.site, row.id))
                assertEquals(row.id, db.rooms(true, 1).rooms.single().id)
                val plan = db.preview(Kind.KEYWORDS, """["新增"]""".toByteArray())
                assertEquals(1, plan.added)
                assertFalse("新增" in db.keywords())
                plan.plan.use { db.merge(it) }
                assertTrue("新增" in db.keywords())
                val repeat = db.preview(Kind.KEYWORDS, """["新增"]""".toByteArray())
                repeat.plan.use { assertEquals(0, repeat.added) }
                db.undo()
                assertFalse("新增" in db.keywords())
            }
        } finally {
            path.delete()
        }
    }
}
