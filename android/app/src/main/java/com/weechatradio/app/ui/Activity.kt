package com.weechatradio.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.weechatradio.app.radio.LiveRadio
import com.weechatradio.app.radio.Radio
import com.weechatradio.app.ui.theme.Console

// The modem73 console's ACTIVITY strip, as on the desktop's modem73 layout
// (wcr activity_bars): the receive level over the last half minute in
// modem73's BARS style, red while this station keys, then >>> STATS.

/** One sample: the level in dB and whether we were keying. */
private class Bar(val db: Float, val tone: Boolean)

private const val SAMPLES = 60
private const val MIN_DB = -80f
private const val ROWS = 6
/** Empty slot: below the scale. */
private const val EMPTY_DB = -100f
/** A Bluetooth station idle with its radio sending silence: one dot, so it shows it is alive. */
private const val ALIVE_DB = -75f

@Composable
fun ActivityStrip(radio: Radio, modifier: Modifier = Modifier) {
    val bars = remember { mutableStateListOf<Bar>() }
    // One sample each time the station reports (twice a second on the real radio).
    LaunchedEffect(radio.tick) {
        val s = radio.status
        val tone = radio.onAir != null
        val live = (radio as? LiveRadio)?.hearing ?: s.radioUp
        val db = when {
            tone -> maxOf(s.inDb, s.outDb).toFloat()
            live -> s.inDb.toFloat()
            s.radioUp -> ALIVE_DB
            else -> EMPTY_DB
        }
        bars.add(Bar(db, tone))
        while (bars.size > SAMPLES) bars.removeAt(0)
    }
    val green = Console.green
    val dim = Console.green.copy(alpha = 0.18f)
    val red = Console.red
    Column(modifier.fillMaxWidth().underline(colors().outline).padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text("ACTIVITY", fontSize = 11.sp, letterSpacing = 2.sp, color = colors().onSurfaceVariant)
        Canvas(Modifier.fillMaxWidth().height(36.dp)) {
            val colW = size.width / SAMPLES
            val rowH = size.height / ROWS
            val gap = 1.dp.toPx()
            val start = SAMPLES - bars.size
            for (i in 0 until SAMPLES) {
                val b = bars.getOrNull(i - start)
                // Rows lit from the bottom, by level on a 0 to -80 dB scale.
                val lit = if (b == null || b.db <= EMPTY_DB) 0f else ((b.db - MIN_DB) / -MIN_DB * ROWS).coerceIn(0.25f, ROWS.toFloat())
                for (row in 0 until ROWS) {
                    val y = size.height - (row + 1) * rowH
                    val fill = (lit - row).coerceIn(0f, 1f)
                    val color = when {
                        fill <= 0f -> dim
                        b?.tone == true -> red
                        else -> green
                    }
                    val h = if (fill > 0f) (rowH - gap) * fill else rowH - gap
                    drawRect(color, Offset(i * colW, y + (rowH - gap - h)), Size(colW - gap, h))
                }
            }
        }
        val lines = radio.lines
        val rx = lines.count { !it.mine && it.kind == com.weechatradio.app.radio.LineKind.Message }
        val tx = lines.count { it.mine }
        val queue = radio.status.queue
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(">>> STATS", fontSize = 12.sp, color = Console.cyan)
            Text(
                buildAnnotatedString {
                    append("RX "); withStyle(SpanStyle(color = Console.green, fontWeight = FontWeight.Bold)) { append("$rx") }
                    append("  TX "); withStyle(SpanStyle(color = Console.red, fontWeight = FontWeight.Bold)) { append("$tx") }
                    append("  Queue "); withStyle(SpanStyle(color = if (queue > 0) Console.red else colors().onSurface, fontWeight = FontWeight.Bold)) { append("$queue") }
                },
                fontSize = 12.sp,
            )
        }
    }
}
