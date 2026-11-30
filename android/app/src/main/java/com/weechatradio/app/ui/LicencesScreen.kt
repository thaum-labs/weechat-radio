package com.weechatradio.app.ui

import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONObject

/** One part of the app and its licence; [texts] point into the licence texts. */
private class Part(val name: String, val version: String, val licence: String, val texts: List<Int>, val crate: Boolean)

private class Licences(val parts: List<Part>, val texts: List<String>)

/**
 * The licences list build-native.sh writes into the APK (licences.json):
 * the app itself, modem73 and what it is built from, the font, the Android
 * libraries, then every Rust crate the phone build links. Null when the
 * list was not built (a build without build-native.sh).
 */
private fun readLicences(context: Context): Licences? = runCatching {
    val j = JSONObject(context.assets.open("licences.json").bufferedReader().use { it.readText() })
    fun parts(key: String, crate: Boolean) = j.getJSONArray(key).let { a ->
        (0 until a.length()).map { i ->
            val p = a.getJSONObject(i)
            val t = p.getJSONArray("texts")
            Part(p.getString("name"), p.optString("version"), p.getString("licence"), (0 until t.length()).map { t.getInt(it) }, crate)
        }
    }
    val texts = j.getJSONArray("texts").let { a -> (0 until a.length()).map { a.getString(it) } }
    Licences(parts("components", false) + parts("crates", true), texts)
}.getOrNull()

/** Settings > About > Open-source licences. Tap a line to read its licence. */
@Composable
fun LicencesScreen(onBack: () -> Unit) {
    val context = LocalContext.current
    val list = remember { readLicences(context) }
    var open by remember { mutableStateOf<Part?>(null) }
    BackHandler { if (open != null) open = null else onBack() }
    val m73 = console()
    val shown = open
    Column(Modifier.fillMaxSize()) {
        if (shown != null) {
            TopBar(shown.name, shown.licence, lead = { BackLead { open = null } })
            LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(16.dp)) {
                if (shown.texts.isEmpty() || list == null) {
                    item {
                        Text(
                            "This crate ships no licence file of its own. It is ${shown.licence}; its text and source are at crates.io/crates/${shown.name}/${shown.version}.",
                            fontSize = 14.sp, lineHeight = 20.sp,
                        )
                    }
                }
                if (list != null) items(shown.texts) { i ->
                    Text(list.texts[i], Modifier.padding(bottom = 24.dp), fontSize = 12.sp, lineHeight = 17.sp, fontFamily = if (m73) null else com.weechatradio.app.ui.theme.Mono)
                }
            }
        } else {
            TopBar(if (m73) "LICENCES" else "Open-source licences", list?.let { "${it.parts.size} parts" }, lead = { BackLead(onBack) })
            if (list == null) {
                Text("The licences list is not in this build.", Modifier.padding(16.dp), fontSize = 14.sp)
            } else {
                val (own, crates) = list.parts.partition { !it.crate }
                LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
                    item {
                        Text(
                            "WeeChat Radio is open source (Apache-2.0). It is built with the parts below; tap one to read its licence.",
                            Modifier.padding(16.dp), fontSize = 14.sp, lineHeight = 20.sp, color = colors().onSurfaceVariant,
                        )
                    }
                    items(own) { p -> LicenceRow(p) { open = p } }
                    item {
                        Text(
                            if (m73) "RUST CRATES (${crates.size})" else "Rust crates (${crates.size})",
                            Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 4.dp),
                            fontSize = if (m73) 11.sp else 14.sp, fontWeight = FontWeight.Medium, color = colors().primary,
                        )
                    }
                    items(crates) { p -> LicenceRow(p) { open = p } }
                    item { Spacer(Modifier.height(16.dp)) }
                }
            }
        }
    }
}

@Composable
private fun LicenceRow(p: Part, onClick: () -> Unit) {
    Column(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 8.dp)) {
        Text(if (p.version.isNotEmpty()) "${p.name} ${p.version}" else p.name, fontSize = 15.sp, lineHeight = 21.sp)
        Text(p.licence, fontSize = 13.sp, lineHeight = 18.sp, color = colors().onSurfaceVariant)
    }
}
