package com.weechatradio.app.ui

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.LockOpen
import androidx.compose.material.icons.filled.VpnKey
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.weechatradio.app.radio.KeySwap
import com.weechatradio.app.radio.Radio
import com.weechatradio.app.ui.theme.Console

// Encryption (2026-12): the same words as the desktop app and the Pi page
// (wcr sealing::words), so every screen says the same thing.

const val ENCRYPT_WARNING =
    "Encryption may be illegal on your band. Amateur licences in the UK, the US and most countries forbid " +
        "messages that hide their meaning. Only switch this on where your licence and band rules allow it. " +
        "You are responsible for how you use it."

const val MAIL_SEALED_WORDS = "Encrypted over the radio. Your mail gateway opens it to send it on, like any mail server."

/** The licence warning, shown before anything is first switched on. */
@Composable
fun EncryptWarning(onYes: () -> Unit, onNo: () -> Unit) {
    AlertDialog(
        onDismissRequest = onNo,
        title = { Text("Encryption and your licence") },
        text = { Text(ENCRYPT_WARNING, fontSize = 15.sp, lineHeight = 21.sp) },
        confirmButton = { Button(onYes) { Text("I understand, switch on") } },
        dismissButton = { TextButton(onNo) { Text("Cancel") } },
    )
}

/**
 * Turn something on, through the warning the first time: [turnOn] runs once
 * the user has accepted it. Returns the pending action to show the dialog for.
 */
fun encryptOn(radio: Radio, turnOn: () -> Unit, ask: (() -> Unit) -> Unit) {
    if (radio.status.encryptAccepted) turnOn() else ask { radio.encrypt("accept"); turnOn() }
}

/** The padlock in a direct chat's top bar: a spinner while keys swap. */
@Composable
fun LockButton(sealed: Boolean, busy: Boolean = false, failed: Boolean = false, onClick: () -> Unit) {
    if (busy) {
        IconButton(onClick, Modifier.size(48.dp)) {
            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp, color = radioColors().warn)
        }
        return
    }
    IconBtn(
        if (sealed) Icons.Filled.Lock else Icons.Filled.LockOpen,
        if (sealed) "Encrypted. Tap to send unencrypted" else "Unencrypted. Tap to encrypt",
        tint = if (failed) colors().error else if (sealed) radioColors().ok else colors().onSurfaceVariant,
        onClick = onClick,
    )
}

/** The two lines of words for a key swap (the desktop's lock bar says the same). */
fun lockWords(v: KeySwap, peer: String, now: Long): Pair<String, String> {
    val left = (v.nextAt - now).coerceAtLeast(0)
    val clock = "%d:%02d".format(left / 60, left % 60)
    return when (v.state) {
        "asking" -> "Asking $peer for its key" to "Waiting for a clear channel · try ${v.tries} of ${v.of}"
        "waiting" -> "Waiting for $peer to answer" to
            (if (v.tries >= v.of) "Last try · giving up in $clock" else "Next try in $clock · try ${v.tries} of ${v.of}")
        "proven" -> "Keys swapped with $peer" to "Encryption proven. The chat unlocks now."
        else -> "No answer from $peer" to "Tried ${v.tries.coerceAtLeast(1)} times. They may be out of range, or not updated yet."
    }
}

/**
 * The lock bar (Tobias 2026-12-07, option A): while keys swap with [peer] it takes the
 * place of the message box. Two station badges with a key travelling between them,
 * a thin line on top, the words, and a cancel X; Try again or Turn off padlock if no
 * answer came. modem73 draws the track as text in its own colours.
 */
@Composable
fun LockBar(v: KeySwap, me: String, peer: String, m73: Boolean, onCancel: () -> Unit, onRetry: () -> Unit) {
    var now by remember { mutableLongStateOf(System.currentTimeMillis() / 1000) }
    LaunchedEffect(v) { while (true) { now = System.currentTimeMillis() / 1000; kotlinx.coroutines.delay(500) } }
    val anim = rememberInfiniteTransition(label = "lock")
    val phase by anim.animateFloat(0f, 1f, infiniteRepeatable(tween(1600, easing = LinearEasing), RepeatMode.Restart), label = "phase")
    val failed = v.state == "failed"
    val proven = v.state == "proven"
    val tone = when {
        m73 && failed -> Console.red
        m73 && proven -> Console.gold
        m73 -> Console.cyan
        failed -> colors().error
        proven -> radioColors().ok
        else -> colors().primary
    }
    val (title, sub) = lockWords(v, peer, now)
    val fill = when {
        v.state == "waiting" && v.nextAt > v.since -> ((now - v.since).toFloat() / (v.nextAt - v.since)).coerceIn(0f, 1f)
        v.state == "asking" -> -1f
        else -> 1f
    }
    Column(
        Modifier.fillMaxWidth().background(if (m73) Console.bg else tone.copy(alpha = 0.10f)),
    ) {
        // The thin line on top: slides while asking, fills while waiting.
        Canvas(Modifier.fillMaxWidth().height(2.dp)) {
            if (fill < 0f) {
                val seg = size.width * 0.28f
                val x0 = -seg + (size.width + seg) * phase
                drawLine(tone, Offset(x0.coerceAtLeast(0f), 0f), Offset((x0 + seg).coerceAtMost(size.width), 0f), size.height)
            } else {
                drawLine(tone, Offset(0f, 0f), Offset(size.width * fill, 0f), size.height)
            }
        }
        Row(
            Modifier.fillMaxWidth().padding(start = 14.dp, end = 8.dp, top = 10.dp, bottom = if (failed) 4.dp else 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (m73) {
                val cells = when (v.state) {
                    "proven" -> "===##==="
                    "failed" -> "===x····"
                    "waiting" -> "=======" + if (phase < 0.5f) "?" else " "
                    else -> { val at = (phase * 8).toInt() % 8; (0 until 8).joinToString("") { if ((it + 8 - at) % 8 < 3) ">" else "·" } }
                }
                Text("[$cells]", color = tone, fontSize = 13.sp, maxLines = 1)
            } else {
                KeyTrack(v.state, me, peer, phase, tone)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(title, fontSize = 14.sp, fontWeight = if (m73) FontWeight.Normal else FontWeight.SemiBold,
                    color = if (m73) tone else colors().onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(sub, fontSize = 12.sp, lineHeight = 16.sp,
                    color = if (m73) tone else colors().onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            if (v.busy) {
                if (m73) ConsoleButton("ESC", color = Console.fg, border = Console.line, onClick = onCancel)
                else IconButton(onCancel, Modifier.size(40.dp)) { Icon(Icons.Filled.Close, "Cancel the key swap") }
            }
        }
        if (failed) {
            Row(
                Modifier.fillMaxWidth().padding(start = 14.dp, end = 14.dp, bottom = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End),
            ) {
                if (m73) {
                    ConsoleButton("TURN OFF", color = Console.fg, border = Console.line, onClick = onCancel)
                    ConsoleButton("TRY AGAIN", color = Console.gold, border = Console.gold, onClick = onRetry)
                } else {
                    OutlinedButton(onCancel) { Text("Turn off padlock") }
                    Button(onRetry) { Text("Try again") }
                }
            }
        }
    }
}

/** Our badge, the key's path and their badge, 80 dp wide. */
@Composable
private fun KeyTrack(state: String, me: String, peer: String, phase: Float, tone: Color) {
    val dim = colors().onSurfaceVariant
    val failed = state == "failed"
    Row(Modifier.width(80.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(24.dp).background(colors().primary, CircleShape), contentAlignment = Alignment.Center) {
            Text(me.take(2).uppercase(), fontSize = 9.5.sp, fontWeight = FontWeight.Bold, color = colors().onPrimary)
        }
        Box(Modifier.weight(1f).height(24.dp), contentAlignment = Alignment.Center) {
            Canvas(Modifier.fillMaxWidth().height(2.dp).padding(horizontal = 3.dp)) {
                val y = size.height / 2
                when (state) {
                    "proven" -> drawLine(tone, Offset(0f, y), Offset(size.width, y), 1.5.dp.toPx())
                    "failed" -> drawLine(tone, Offset(0f, y), Offset(size.width, y), 1.5.dp.toPx(),
                        pathEffect = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 3.dp.toPx())))
                    else -> drawLine(dim, Offset(0f, y), Offset(size.width, y), 1.5.dp.toPx(),
                        pathEffect = PathEffect.dashPathEffect(floatArrayOf(1.5.dp.toPx(), 3.5.dp.toPx())))
                }
            }
            when (state) {
                "proven" -> Icon(Icons.Filled.Lock, null, Modifier.size(16.dp), tint = tone)
                "failed" -> Text("×", color = tone, fontWeight = FontWeight.Bold, fontSize = 15.sp)
                "waiting" -> Icon(Icons.Filled.VpnKey, null, Modifier.align(Alignment.CenterStart).size(14.dp), tint = tone)
                else -> {
                    val f = phase * phase * (3 - 2 * phase)
                    Box(Modifier.fillMaxWidth().padding(horizontal = 2.dp)) {
                        Icon(Icons.Filled.VpnKey, null, Modifier.align(androidx.compose.ui.BiasAlignment(-1f + 2f * f, 0f)).size(14.dp), tint = tone)
                    }
                }
            }
        }
        Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
            if (state == "waiting") {
                Box(Modifier.requiredSize((24 + 12 * phase).dp).alpha(1f - phase).border(1.5.dp, tone, CircleShape))
            }
            Box(Modifier.size(24.dp).background(colors().surface, CircleShape).border(1.5.dp, if (failed) tone else dim, CircleShape),
                contentAlignment = Alignment.Center) {
                Text(peer.take(2).uppercase(), fontSize = 9.5.sp, fontWeight = FontWeight.Bold, color = if (failed) tone else colors().onSurface)
            }
        }
    }
}
