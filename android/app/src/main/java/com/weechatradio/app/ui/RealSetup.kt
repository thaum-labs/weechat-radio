package com.weechatradio.app.ui

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.MyLocation
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import com.weechatradio.app.radio.LiveRadio
import com.weechatradio.app.ui.theme.Mono

// Setup on the real radio (Tobias 2026-11-28): found from Settings > Run setup
// again (and on the very first start), every change is saved the moment it is
// made, and the phone's permissions are asked on the first page, not the last.

enum class RealStep(val title: String) { Permissions("Permissions"), Radio("Your radio"), You("Callsign and locator"), Channel("Frequency and preset") }

/** One permission the app asks for, and what it is used for. */
private class Need(val name: String, val why: String, val perms: List<String>)

private fun needs(): List<Need> = buildList {
    if (Build.VERSION.SDK_INT >= 31) add(Need("Nearby devices", "To reach your radio over Bluetooth. Needed.", listOf(Manifest.permission.BLUETOOTH_CONNECT)))
    if (Build.VERSION.SDK_INT >= 33) add(Need("Notifications", "Shows the station is listening while the screen is off.", listOf(Manifest.permission.POST_NOTIFICATIONS)))
    add(Need("Location", "Only for Use GPS on your locator. Optional.", listOf(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION)))
}

private fun granted(context: Context, n: Need) = n.perms.any { ContextCompat.checkSelfPermission(context, it) == PackageManager.PERMISSION_GRANTED }

@Composable
fun RealSetupScreen(radio: LiveRadio, start: RealStep, onClose: () -> Unit, onDone: () -> Unit) {
    var step by rememberSaveable { mutableStateOf(start) }
    val steps = RealStep.entries
    val last = step == steps.last()
    val m73 = console()
    Column(Modifier.fillMaxSize()) {
        TopBar(
            "Set up", "Step ${step.ordinal + 1} of ${steps.size} · changes save as you go", titleSize = 20.sp,
            lead = { IconBtn(Icons.Filled.Close, "Close", onClick = onClose) },
        )
        Row(Modifier.padding(start = 16.dp, end = 16.dp, bottom = 4.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            steps.forEach { s ->
                Box(Modifier.weight(1f).height(4.dp).clip(RoundedCornerShape(if (m73) 0.dp else 2.dp)).background(if (s.ordinal <= step.ordinal) colors().primary else colors().secondaryContainer))
            }
        }
        Column(
            Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(step.title, Modifier.padding(horizontal = 16.dp), fontSize = if (m73) 16.sp else 26.sp, fontWeight = if (m73) FontWeight.Bold else null)
            when (step) {
                RealStep.Permissions -> StepAsk(radio)
                RealStep.Radio -> StepRealRadio(radio)
                RealStep.You -> StepCall(radio)
                RealStep.Channel -> RadioSettings(radio)
            }
        }
        Row(
            Modifier.fillMaxWidth().background(colors().surfaceContainer).padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (step.ordinal > 0) TextButton({ step = steps[step.ordinal - 1] }, Modifier.weight(1f)) { Text("Back", fontSize = 15.sp) }
            Button({ if (last) onDone() else { step = steps[step.ordinal + 1] } }, Modifier.weight(2f)) {
                Text(if (last) "Done" else "Next: " + steps[step.ordinal + 1].title.lowercase(), fontSize = 15.sp)
            }
        }
        radio.note?.let { Note(it, Modifier.padding(8.dp)) }
    }
}

/** Page 1: ask for every permission at once, then show which ones the phone gave. */
@Composable
private fun StepAsk(radio: LiveRadio) {
    val context = LocalContext.current
    val all = remember { needs() }
    // Re-read twice a second, so a permission given in the phone's settings shows at once.
    val have = remember(radio.tick) { all.associate { it.name to granted(context, it) } }
    var asked by rememberSaveable { mutableStateOf(false) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { asked = true }
    LaunchedEffect(Unit) {
        val missing = all.filterNot { granted(context, it) }.flatMap { it.perms }
        if (!asked && missing.isNotEmpty()) { ask.launch(missing.toTypedArray()) } else { asked = true }
    }
    Text(
        "The phone asks for these now. Each is used only for what it says.",
        Modifier.padding(horizontal = 16.dp), fontSize = 14.sp, lineHeight = 20.sp, color = colors().onSurfaceVariant,
    )
    all.forEach { n ->
        val ok = have[n.name] == true
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            if (ok) Icon(Icons.Filled.Check, null, Modifier.size(20.dp), tint = radioColors().ok)
            else Text("!", Modifier.width(20.dp), fontSize = 16.sp, fontWeight = FontWeight.Bold, color = radioColors().warn)
            Column(Modifier.weight(1f)) {
                Text(n.name, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                Text(if (ok) n.why else "Not allowed. " + n.why, fontSize = 13.sp, lineHeight = 18.sp, color = colors().onSurfaceVariant)
            }
            if (!ok) {
                // Once the phone has said no it will not ask again: its settings page is the way.
                if (asked) TextButton({ openAppSettings(context) }) { Text("Settings") }
                else TextButton({ ask.launch(n.perms.toTypedArray()) }) { Text("Allow") }
            }
        }
    }
    OnOffRow(
        "Listen in background", "Keeps listening with the screen off. Saved at once.",
        radio.status.listenInBackground,
    ) { on -> radio.update { it.copy(listenInBackground = on, listening = true) } }
}

/** Page 2: the paired radio, its live state, and the one-time settings on the radio itself. */
@Composable
private fun StepRealRadio(radio: LiveRadio) {
    val context = LocalContext.current
    val state = radioState(radio)
    Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        StatusCard(state, radio.headline.first, radio.headline.second)
        Text("Radio: ${radio.status.rig}", fontSize = 15.sp, fontFamily = Mono)
        Text(
            "Pair the radio in the phone's Bluetooth settings first (one time). The app uses the first paired VR-N76 or UV-PRO family radio and reconnects by itself.",
            fontSize = 14.sp, lineHeight = 20.sp, color = colors().onSurfaceVariant,
        )
        OutlinedButton({ runCatching { context.startActivity(Intent(Settings.ACTION_BLUETOOTH_SETTINGS)) } }) { Text("Open Bluetooth settings") }
        Text("On the radio, once", fontSize = 15.sp, fontWeight = FontWeight.Medium)
        listOf(
            "Squelch 0, so short data bursts are not cut off",
            "Menu > General Settings > KISS TNC off",
            "Menu > General Settings > Digital Mode off",
            "Close the HT phone app: the radio takes one Bluetooth client at a time",
        ).forEach { Text("•  $it", fontSize = 14.sp, lineHeight = 20.sp) }
    }
}

/** Page 3: callsign and locator, each saved as it is typed. */
@Composable
private fun StepCall(radio: LiveRadio) {
    val s = radio.status
    var call by rememberSaveable { mutableStateOf(s.call) }
    var grid by rememberSaveable { mutableStateOf(s.grid) }
    var gpsWords by rememberSaveable { mutableStateOf("") }
    val useGps = rememberGpsGrid { g, words ->
        gpsWords = words
        if (g != null) { grid = g; radio.update { it.copy(grid = g) } }
    }
    Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        OutlinedTextField(
            call, { call = it.uppercase(); radio.update { st -> st.copy(call = call.trim()) } }, Modifier.fillMaxWidth(),
            label = { Text("Callsign") }, singleLine = true, textStyle = TextStyle(fontFamily = Mono, fontSize = 15.sp),
            supportingText = { Text("Every frame carries it. Add /M, /P or /A if you operate that way.") },
        )
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            OutlinedTextField(
                grid, { grid = it.uppercase(); radio.update { st -> st.copy(grid = grid.trim()) } }, Modifier.weight(1f),
                label = { Text("Locator") }, singleLine = true, textStyle = TextStyle(fontFamily = Mono, fontSize = 15.sp),
            )
            FilledTonalButton(useGps, contentPadding = PaddingValues(start = 12.dp, end = 16.dp)) {
                Icon(Icons.Filled.MyLocation, null, Modifier.size(18.dp)); Spacer(Modifier.width(8.dp)); Text("Use GPS")
            }
        }
        Small(gpsWords.ifEmpty { "Use GPS fills it from the phone's location. Used for the map." })
        RestartForCallsign(radio)
    }
}

/** A switch row for setup: the console writes it as "[x] on". */
@Composable
private fun OnOffRow(title: String, sub: String, on: Boolean, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Column(Modifier.weight(1f)) {
            Text(title, fontSize = 15.sp, fontWeight = FontWeight.Medium)
            Text(sub, fontSize = 13.sp, lineHeight = 18.sp, color = colors().onSurfaceVariant)
        }
        if (console()) {
            Text(
                if (on) "[x] on" else "[ ] off",
                Modifier.clickable { onChange(!on) }.padding(8.dp),
                fontSize = 13.sp, color = if (on) radioColors().ok else colors().onSurfaceVariant,
            )
        } else Switch(on, onChange)
    }
}

private fun openAppSettings(context: Context) {
    runCatching {
        context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
    }
}
