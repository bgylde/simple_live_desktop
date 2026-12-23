package org.simplelive.mobile

import android.content.res.AssetManager
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray

private data class License(val name: String, val files: List<String>, val license: String = "")

private fun AssetManager.licenseText(path: String) =
    open("licenses/$path").bufferedReader().use { it.readText() }

private fun AssetManager.licenseIndex() = buildList {
    add(License("Simple Live · GPL-3.0-only", listOf("LICENSE")))
    add(License("第三方声明", listOf("THIRD_PARTY_NOTICES.md")))
    for (folder in listOf("gradle", "rust")) {
        val entries = JSONArray(licenseText("$folder/index.json"))
        repeat(entries.length()) {
            val entry = entries.getJSONObject(it)
            val title = if (folder == "gradle") entry.getString("coordinate")
                else "${entry.getString("name")} ${entry.getString("version")}"
            val files = entry.getJSONObject("files")
            add(License(title, files.keys().asSequence().map { "$folder/${files.getString(it)}" }.distinct().toList(),
                entry.optString("license")))
        }
    }
}

@Composable
internal fun Licenses(app: MobileApp, back: () -> Unit) {
    var selected by rememberSaveable { mutableStateOf<String?>(null) }
    var index by remember { mutableStateOf<List<License>?>(null) }
    var failed by remember { mutableStateOf(false) }
    var filter by rememberSaveable { mutableStateOf("") }
    val list = key(filter) { rememberLazyListState() }
    LaunchedEffect(app) {
        index = withContext(Dispatchers.IO) { runCatching { app.assets.licenseIndex() }.getOrNull() }
        failed = index == null
    }
    val entry = index?.firstOrNull { it.name == selected }
    fun up() {
        if (selected != null) selected = null else back()
    }
    BackHandler(selected != null) { up() }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = ::up) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "返回") }
            Text(entry?.name ?: "开源许可", style = MaterialTheme.typography.titleMedium,
                maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        when {
            failed -> Text("无法读取随包许可文件")
            index == null -> LinearProgressIndicator(Modifier.fillMaxWidth())
            entry == null -> {
                OutlinedTextField(filter, { filter = it.take(128) }, Modifier.fillMaxWidth().padding(horizontal = 12.dp),
                    singleLine = true, placeholder = { Text("查找组件或许可证") })
                val matches = remember(index, filter) {
                    index.orEmpty().filter {
                        it.name.contains(filter.trim(), ignoreCase = true) || it.license.contains(filter.trim(), ignoreCase = true)
                    }
                }
                LazyColumn(state = list) {
                    if (matches.isEmpty()) item { Text("未找到匹配的组件", Modifier.padding(16.dp)) }
                    items(matches) { license ->
                        ListItem(headlineContent = { Text(license.name) },
                            supportingContent = license.license.takeIf { it.isNotBlank() }?.let { { Text(it) } },
                            modifier = Modifier.clickable { selected = license.name })
                    }
                }
            }
            else -> {
                val lines by produceState<List<String>?>(null, entry) {
                    value = withContext(Dispatchers.IO) {
                        runCatching { entry.files.flatMap { app.assets.licenseText(it).replace("\r\n", "\n").split("\n\n") } }
                            .getOrElse { listOf("无法读取许可正文") }
                    }
                }
                if (lines == null) LinearProgressIndicator(Modifier.fillMaxWidth())
                LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    items(lines.orEmpty()) { Text(it, style = MaterialTheme.typography.bodySmall) }
                }
            }
        }
    }
}
