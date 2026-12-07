package com.weechatradio.app.radio

import android.content.Context
import android.content.Intent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/**
 * Everything the screens need from a station. [SimulatedRadio] fakes it until
 * the real link to the radio (Phase 0) is built; the screens never know which.
 * Reads are Compose state, so screens redraw when they change.
 */
interface Radio {
    val status: Status
    /** The message being keyed now, or null. */
    val onAir: OnAir?
    /** The open chat: "#bulletin", a room or a callsign. */
    val channel: String
    val channels: List<Channel>
    val heard: List<Heard>
    /** Stations for the live map, ours first. */
    val stations: List<MapStation>
    /** Lines of the open chat, oldest first. */
    val lines: List<Line>
    val mails: List<Mail>
    /** Frames heard or sent, newest first. */
    val frames: List<Frame>
    /** A short note for the snackbar, or null. */
    val note: String?
    /** Moves on while the station runs, to scroll the waterfall. */
    val tick: Int

    fun update(change: (Status) -> Status)
    fun openChannel(name: String)
    fun send(text: String)
    /** Swipe on the Chats list: delete a direct chat or leave a group, with its lines. #bulletin stays. */
    fun removeChat(name: String)
    /** Swipe on the Chats list: empty a chat's lines; it stays on the list. */
    fun clearChat(name: String)
    /** Stop keying now. */
    fun stopTx()
    /** Take back the last queued line (snackbar UNDO). */
    fun undoQueued()
    /** Tune to a frequency and preset. On Bluetooth the radio is set by hand, so this says what to dial. */
    fun tune(freq: String, emission: String, preset: String)
    /** Pull a waiting mail's body through the gateway. */
    fun getMail(id: Long)
    fun readMail(id: Long)
    fun sendMail(to: String, subject: String, body: String, attachment: Attachment?)
    fun deleteMail(id: Long)
    fun dismissNote()
    /** Encryption, as the desktop's /encrypt: "accept" (the licence warning), "default on|off" or "CALL on|off|retry". */
    fun encrypt(value: String)
}

/** What [Radio.encrypt] changes in [Status], shown at once while the station saves it. */
fun Status.withEncrypt(value: String): Status {
    val w = value.trim().split(Regex("\\s+"))
    return when {
        w == listOf("accept") -> copy(encryptAccepted = true)
        w.size == 2 && w[0] == "default" -> copy(encryptDefault = w[1] == "on")
        w.size == 2 && w[1] == "retry" -> copy(encryptSwaps = encryptSwaps + (w[0].uppercase() to KeySwap("asking", 1)))
        // Off also stops a key swap, so the chat unlocks at once.
        w.size == 2 -> copy(
            encryptChats = encryptChats + (w[0].uppercase() to (w[1] == "on")),
            encryptSwaps = if (w[1] == "on") encryptSwaps else encryptSwaps - w[0].uppercase(),
        )
        else -> this
    }
}

/**
 * One station for the app's whole life, shared by the screens and the
 * listening service. The app switches it to the real station ([LiveRadio])
 * as it opens; the simulated radio is only for the screenshot tests.
 */
object Station {
    private val simulated by lazy { SimulatedRadio() }
    private var live: LiveRadio? = null

    var radio: Radio by mutableStateOf<Radio>(simulated)
        private set

    /** True while the app is on screen (MainActivity started); new lines then do not notify. */
    @Volatile var visible = false

    /** What a tapped notification asks to open ("chat:<name>" or "mail:<id>"); the app clears it. */
    var openRequest by mutableStateOf<String?>(null)

    fun useReal(context: Context, on: Boolean) {
        radio = if (on) live ?: LiveRadio(context.applicationContext, withIdentity(context, simulated.status)).also { live = it } else simulated
    }

    /** What the user saved in Settings: callsign, locator, frequency and preset. */
    private fun withIdentity(context: Context, s: Status): Status {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        fun saved(key: String, now: String) = prefs.getString(key, null)?.takeIf { it.isNotBlank() } ?: now
        return s.copy(
            call = saved(CALL, s.call),
            grid = saved(GRID, s.grid),
            freq = saved(FREQ, s.freq),
            preset = saved(PRESET, s.preset),
            // A phone that already has a callsign saved finished setup before this was kept.
            setUp = prefs.getBoolean(SETUP_DONE, prefs.contains(CALL)),
            listenInBackground = prefs.getBoolean(LISTEN_BG, s.listenInBackground),
        )
    }

    const val PREFS = "settings"
    const val CALL = "call"
    const val GRID = "grid"
    const val FREQ = "freq"
    const val PRESET = "preset"
    const val BT_FAST = "bt_vhf_fast"
    const val SETUP_DONE = "setup_done"
    const val LISTEN_BG = "listen_in_background"
    /** False after Stop station on the Radio page, until Start station. */
    const val STATION_ON = "station_on"

    /**
     * Start or stop the station from the Radio page. The station lives as
     * long as the app, so the app starts again at once with it on or off.
     */
    fun switchStation(context: Context, on: Boolean) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean(STATION_ON, on).commit()
        ListeningService.stop(context)
        restartApp(context)
    }

    /**
     * Start the app again from scratch. The station reads its callsign once at
     * start (as on the desktop), so a new callsign needs a fresh start.
     */
    fun restartApp(context: Context) {
        val launch = context.packageManager.getLaunchIntentForPackage(context.packageName) ?: return
        context.startActivity(Intent.makeRestartActivityTask(launch.component).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        Runtime.getRuntime().exit(0)
    }
}
