package com.weechatradio.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.SystemUpdate
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.weechatradio.app.AppUpdate
import com.weechatradio.app.ui.theme.Console

/**
 * "Update available" above the bottom bar on the four tabs, like the desktop's
 * "update available" link. Later hides it for that version; Settings > About
 * still offers it.
 */
@Composable
fun UpdateBanner(offer: AppUpdate.Offer) {
    val context = LocalContext.current
    val later = { AppUpdate.hide(context, offer.version) }
    val update = { AppUpdate.download(context, offer) }
    if (console()) {
        val line = colors().outline
        Row(
            Modifier.fillMaxWidth().height(48.dp)
                .drawBehind { drawLine(line, Offset(0f, 0f), Offset(size.width, 0f), 1.dp.toPx()) }
                .padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text("NEW", fontSize = 13.sp, fontWeight = FontWeight.Bold, letterSpacing = 1.sp, color = Console.orange)
            Text(offer.version, Modifier.weight(1f), fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            ConsoleButton("LATER", onClick = later)
            ConsoleButton("UPDATE", color = Console.green, border = Console.green, onClick = update)
        }
        return
    }
    Row(
        Modifier.padding(horizontal = 12.dp, vertical = 8.dp).fillMaxWidth()
            .clip(RoundedCornerShape(12.dp)).background(colors().secondaryContainer)
            .padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(Icons.Filled.SystemUpdate, null, Modifier.size(20.dp), tint = colors().onSecondaryContainer)
        Column(Modifier.weight(1f).padding(start = 4.dp)) {
            Text("Update available", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = colors().onSecondaryContainer, maxLines = 1)
            Text("Version ${offer.version}", fontSize = 12.sp, lineHeight = 16.sp, color = colors().onSecondaryContainer, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        TextButton(later) { Text("Later") }
        Button(update) { Text("Update") }
    }
}
