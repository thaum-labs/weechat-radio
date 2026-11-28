package com.weechatradio.app.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.OpenableColumns
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.Image
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.ByteArrayOutputStream
import java.io.File
import kotlin.concurrent.thread

// Files in and out of the app: pick one to send, save one that came in.

/** A file picked to send: its name and bytes. */
class Picked(val name: String, val data: ByteArray)

private val PICTURE = Regex("""\.(jpe?g|png|webp|gif|heic|bmp)$""", RegexOption.IGNORE_CASE)

fun isPicture(name: String) = PICTURE.containsMatchIn(name)

/** Read a picked file off the main thread; [done] runs on the main thread (null if it could not be read). */
private fun readPicked(context: Context, uri: Uri, done: (Picked?) -> Unit) {
    val main = android.os.Handler(context.mainLooper)
    thread(name = "read-file", isDaemon = true) {
        val picked = runCatching {
            val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            } ?: uri.lastPathSegment?.substringAfterLast('/') ?: "file"
            val data = context.contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: return@runCatching null
            Picked(name, data)
        }.getOrNull()
        main.post { done(picked) }
    }
}

/**
 * "Attach" for a screen: [open] shows the app's own small sheet first (Photo,
 * File, Cancel), so leaving is always one tap or the back gesture. Photo opens
 * the phone's photo picker, File its file browser; [onPicked] gets the file
 * once it is read.
 */
class Attach internal constructor(internal val photo: () -> Unit, internal val file: () -> Unit) {
    var open by mutableStateOf(false)
}

@Composable
fun rememberAttach(onPicked: (Picked) -> Unit): Attach {
    val context = LocalContext.current
    val got = { uri: Uri? ->
        if (uri != null) readPicked(context, uri) { p ->
            if (p == null) Toast.makeText(context, "Could not read that file", Toast.LENGTH_SHORT).show() else onPicked(p)
        }
    }
    val photo = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { got(it) }
    val file = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { got(it) }
    return remember {
        Attach(
            photo = { photo.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
            file = { file.launch(arrayOf("*/*")) },
        )
    }
}

/** The sheet [Attach.open] shows: Photo, File, Cancel. Back or a tap outside closes it. */
@Composable
fun AttachSheet(a: Attach, fileNote: String, photoNote: String = "Made small enough for the air") {
    if (!a.open) return
    val close = { a.open = false }
    BackHandler(onBack = close)
    Sheet(close) {
        Text("Attach", Modifier.padding(horizontal = 24.dp, vertical = 8.dp), fontSize = 18.sp, fontWeight = FontWeight.Medium)
        AttachRow(Icons.Filled.Image, "Photo", photoNote) { close(); a.photo() }
        AttachRow(Icons.Filled.AttachFile, "File", fileNote) { close(); a.file() }
        TextButton(close, Modifier.align(Alignment.End).padding(end = 16.dp, top = 4.dp)) { Text("Cancel", fontSize = 15.sp) }
    }
}

@Composable
private fun AttachRow(icon: androidx.compose.ui.graphics.vector.ImageVector, title: String, sub: String, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 24.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Icon(icon, null, tint = colors().primary)
        Column {
            Text(title, fontSize = 16.sp)
            Text(sub, fontSize = 13.sp, color = colors().onSurfaceVariant)
        }
    }
}

/**
 * A picture made small enough for the air: JPEG, made smaller and softer
 * until it fits [maxBytes]. Null if it is not a picture or cannot get that small.
 */
fun shrinkPicture(data: ByteArray, maxBytes: Int): ByteArray? {
    val full = BitmapFactory.decodeByteArray(data, 0, data.size) ?: return null
    var side = 640
    while (side >= 96) {
        val scale = side.toFloat() / maxOf(full.width, full.height)
        val bmp = if (scale < 1f) Bitmap.createScaledBitmap(full, (full.width * scale).toInt().coerceAtLeast(1), (full.height * scale).toInt().coerceAtLeast(1), true) else full
        for (q in intArrayOf(70, 50, 35, 25)) {
            val out = ByteArrayOutputStream()
            bmp.compress(Bitmap.CompressFormat.JPEG, q, out)
            if (out.size() <= maxBytes) return out.toByteArray()
        }
        side = side * 3 / 4
    }
    return null
}

/** "Save a copy" of a file the station received: asks where, then copies it there. */
@Composable
fun rememberFileSaver(): (path: String) -> Unit {
    val context = LocalContext.current
    var pending by remember { mutableStateOf<String?>(null) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
        val from = pending
        pending = null
        if (uri == null || from == null) return@rememberLauncherForActivityResult
        val ok = runCatching {
            context.contentResolver.openOutputStream(uri)?.use { out -> File(from).inputStream().use { it.copyTo(out) } } != null
        }.getOrDefault(false)
        Toast.makeText(context, if (ok) "Saved" else "Could not save it", Toast.LENGTH_SHORT).show()
    }
    return { path ->
        if (!File(path).exists()) {
            Toast.makeText(context, "The file is no longer on the phone", Toast.LENGTH_SHORT).show()
        } else {
            pending = path
            launcher.launch(File(path).name)
        }
    }
}
