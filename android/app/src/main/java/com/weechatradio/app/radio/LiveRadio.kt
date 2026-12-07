package com.weechatradio.app.radio

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONArray
import org.json.JSONObject
import uniffi.wcr_mobile.StationSetup
import uniffi.wcr_mobile.chatSendFile
import uniffi.wcr_mobile.stationCall
import uniffi.wcr_mobile.chatSend
import uniffi.wcr_mobile.chatClear
import uniffi.wcr_mobile.chatRemove
import uniffi.wcr_mobile.chatReport
import uniffi.wcr_mobile.chatSnapshot
import uniffi.wcr_mobile.radioSetting
import uniffi.wcr_mobile.startStation
import uniffi.wcr_mobile.stationStatus
import kotlin.concurrent.thread

/**
 * The real station (Phase 0): the wcr node and modem73 run on the phone and
 * reach the radio over [RadioLink]. Only real things show: radio status,
 * chat, mail, the frames on the air and the stations heard, all from the
 * station itself. Nothing here is sample data.
 */
class LiveRadio(
    private val context: Context,
    start: Status,
    private val sample: Radio = SimulatedRadio(start, live = false),
) : Radio by sample {
    override var status by mutableStateOf(start.copy(link = Link.Bluetooth, btAudio = BtAudio.Modem73, real = true, radioUp = false, radioNote = "starting…"))
        private set
    override var channel by mutableStateOf("#bulletin")
        private set
    override var channels by mutableStateOf(listOf(Channel("#bulletin", ChannelKind.Room, "", "")))
        private set
    override var heard by mutableStateOf(emptyList<Heard>())
        private set
    override var onAir by mutableStateOf<OnAir?>(null)
        private set
    override var note by mutableStateOf<String?>(null)
        private set
    override var tick by mutableIntStateOf(0)
        private set
    /** Experimental vhf-fast over Bluetooth (the desktop's BT FAST, QA #392). Saved for the next start. */
    var btFast by mutableStateOf(context.getSharedPreferences(Station.PREFS, Context.MODE_PRIVATE).getBoolean(Station.BT_FAST, false))
        private set

    /** The presets this Bluetooth link can run now. */
    val presetsAllowed: Set<String> get() = if (btFast) BT_PRESETS + "vhf-fast" else BT_PRESETS

    /**
     * The switch alone moves the radio: on runs vhf-fast now, off goes back to
     * the preset it ran before (vhf-fm if that is not known).
     */
    fun switchBtFast(on: Boolean) {
        val prefs = context.getSharedPreferences(Station.PREFS, Context.MODE_PRIVATE)
        val next = if (on) {
            if (status.preset != "vhf-fast") prefs.edit().putString(BT_FAST_BEFORE, status.preset).apply()
            "vhf-fast"
        } else {
            prefs.getString(BT_FAST_BEFORE, null)?.takeIf { it in BT_PRESETS } ?: "vhf-fm"
        }
        btFast = on
        status = status.copy(preset = next)
        prefs.edit().putBoolean(Station.BT_FAST, on).putString(Station.PRESET, next).apply()
        thread(isDaemon = true) {
            // The same two commands the desktop sends: /btfast, then /preset.
            val err = runCatching { radioSetting("bt_vhf_fast", if (on) "on" else "off") ?: radioSetting("preset", next) }
                .getOrElse { it.message ?: "$it" }
            main.post { show(err?.let { "Saved for the next start. The station said: $it" } ?: if (on) "Now running vhf-fast (experimental)" else "Back to $next") }
        }
    }

    override val mails: List<Mail> = emptyList()
    override val frames: List<Frame> = emptyList()
    /**
     * Us first, then every station this radio heard with its locator (kept
     * after the station's own ten-minute heard list lets it go), then the
     * stations on the network map, as the website's map shows them.
     */
    override val stations: List<MapStation>
        get() {
            val me = gridToLatLon(status.grid) ?: (51.5 to -0.1)
            val now = System.currentTimeMillis() / 1000
            val mine = status.call.uppercase()
            val air = airGrids.values.filter { it.call.uppercase() != mine }.mapNotNull { h ->
                val (lat, lon) = gridToLatLon(h.grid) ?: return@mapNotNull null
                MapStation(
                    h.call, lat, lon, Mode.entries.firstOrNull { it.id == h.mode } ?: Mode.Radio, h.grid,
                    whenText(h.lastHeard), h.snr?.toInt(),
                    live = h.medium != "inet" && h.medium != "lan" && now - h.lastHeard < 1800,
                )
            }
            val onAir = air.map { it.call.uppercase() }.toSet()
            val net = netStations.filter { it.call.uppercase() != mine && it.call.uppercase() !in onAir }
            return listOf(MapStation(status.call, me.first, me.second, status.mode, status.grid, "", null, false)) + air + net
        }

    /** Locators heard over the air, by callsign: the station only lists the last ten minutes. */
    private var airGrids by mutableStateOf(emptyMap<String, HeardRow>())
    /** Stations on the network map (the hub's list, as on weechatradio.com), refreshed every two minutes. */
    private var netStations by mutableStateOf(emptyList<MapStation>())
    /** How the last network map read went, for the debug log. */
    private var netNote = "not read yet"

    /** Mail in the station's store, newest first. */
    var inbox by mutableStateOf(emptyList<LiveMail>())
        private set
    /** Mail we sent or are sending (outbox and sent), newest first. */
    var sentMail by mutableStateOf(emptyList<LiveMail>())
        private set
    /** Headers waiting at the gateway (Radio+). */
    var waitingMail by mutableStateOf(emptyList<WaitingMail>())
        private set
    var mailTab by mutableStateOf(MailTab())
        private set
    /** Frames heard and sent, newest first. */
    var traffic by mutableStateOf(emptyList<TrafficRow>())
        private set
    /** Every station heard, newest first. */
    var heardAll by mutableStateOf(emptyList<HeardRow>())
        private set

    /** The big line on the Radio tab and why, from hard evidence only. */
    var headline by mutableStateOf("NOT LINKED" to "starting the station…")
        private set

    /** Everything needed to see why the link does or does not work, as text to paste. */
    fun debugLog(): String = buildString {
        appendLine("weechat-radio Android ${com.weechatradio.app.BuildConfig.VERSION_NAME} debug log, ${java.time.LocalDateTime.now().withNano(0)}")
        appendLine("Headline: ${headline.first} (${headline.second})")
        appendLine("\n== Radio link (app Bluetooth)")
        link.log().forEach { appendLine(it) }
        appendLine("\n== Facts")
        facts.forEach { (k, v) -> appendLine("$k: $v") }
        appendLine("\n== Station log (last 150 lines)")
        appendLine(runCatching { uniffi.wcr_mobile.stationLog(150u) }.getOrElse { "cannot read: $it" })
        appendLine("\n== Station status")
        appendLine(lastStatusJson)
    }

    /** True while audio from the radio is arriving now (the last 5 s). */
    var hearing by mutableStateOf(false)
        private set

    /** The station heard most recently by radio, and how long ago: "XX0BBB · 2 min ago". */
    var lastHeard by mutableStateOf("nobody yet")
        private set

    /** Everything the station reports, for Copy debug log: plain facts, nothing made up. */
    var facts by mutableStateOf(listOf("Station" to "starting…"))
        private set

    private var chats by mutableStateOf(emptyMap<String, List<Line>>())
    override val lines: List<Line> get() = chats[channel].orEmpty()

    private var lastFromRadio = 0L
    private var fromRadioAt = 0L
    private var lastConfirms = 0L
    private var confirmAt = 0L
    private var lastStatusJson = "(the station has not answered)"
    private val main = Handler(Looper.getMainLooper())
    private val link = RadioLink(context)

    /** Off when the user pressed Stop station on the Radio page; it stays off until Start station. */
    val stationOn: Boolean = context.getSharedPreferences(Station.PREFS, Context.MODE_PRIVATE).getBoolean(Station.STATION_ON, true)

    init {
        val radioName = link.pairedRadios().firstOrNull()?.name ?: "VR-N76"
        status = status.copy(rig = radioName, btAddress = link.pairedRadios().firstOrNull()?.address ?: "")
        if (stationOn) runStation(start, radioName) else {
            // Nothing is heard or sent: no radio link, no station, no background listening.
            status = status.copy(listening = false, radioNote = "station stopped")
            headline = "STATION STOPPED" to "nothing is heard or sent until you press Start station"
            facts = listOf("Station" to "stopped by you on the Radio page")
            thread(name = "stopped", isDaemon = true) {
                var n = 0
                while (true) {
                    main.post { tick++ }
                    if (n % NET_EVERY == 0) fetchNetwork()
                    n++
                    Thread.sleep(POLL_MS)
                }
            }
        }
    }

    private fun runStation(start: Status, radioName: String) {
        link.start()
        val setup = StationSetup(
            home = context.filesDir.resolve("wcr").path,
            callsign = start.call,
            grid = start.grid,
            mode = start.mode.id,
            frequencyKhz = khz(start.freq).toUInt(),
            // Only Bluetooth-safe presets run over the radio's audio channel.
            preset = if (start.preset in presetsAllowed) start.preset else "vhf-fm",
            modem73 = context.applicationInfo.nativeLibraryDir + "/libmodem73.so",
            radioPort = link.port.toUShort(),
            radioName = radioName,
            btVhfFast = btFast,
        )
        thread(name = "station", isDaemon = true) {
            val err = runCatching { startStation(setup) }.getOrElse { it.message ?: "$it" }
            if (err != null) {
                Log.w(TAG, "station did not start: $err")
                main.post { status = status.copy(radioUp = false, radioNote = err); facts = listOf("Station" to "did not start: $err"); headline = "STATION DID NOT START" to err; show(err) }
                return@thread
            }
            var n = 0
            while (true) {
                val st = runCatching { stationStatus() }.getOrDefault("")
                val chat = runCatching { chatSnapshot() }.getOrDefault("")
                main.post { apply(st, chat) }
                if (n % 4 == 0) fetchTraffic()
                if (n % 6 == 0) fetchMail()
                if (n % NET_EVERY == 0) fetchNetwork()
                n++
                Thread.sleep(POLL_MS)
            }
        }
    }

    private fun apply(statusJson: String, chatJson: String) {
        tick++
        if (statusJson.isNotEmpty()) runCatching { applyStatus(JSONObject(statusJson)) }
        else if (!headline.first.startsWith("STATION")) headline = "NOT LINKED" to "the station is not answering yet"
        if (chatJson.isNotEmpty()) runCatching { applyChat(JSONObject(chatJson)) }
    }

    private fun applyStatus(j: JSONObject) {
        j.optString("stopped").takeIf { it.isNotEmpty() }?.let {
            status = status.copy(radioUp = false, radioNote = "station stopped: $it")
            headline = "STATION STOPPED" to it
            return
        }
        val inDb = j.optDouble("audio_in_db", -90.0)
        val outDb = j.optDouble("audio_out_db", -90.0)
        val khz = j.optInt("freq_khz", 0)
        status = status.copy(
            radioUp = j.optBoolean("tnc_ok", false),
            radioNote = j.optString("tnc"),
            preset = j.optString("preset").ifEmpty { status.preset },
            freq = if (khz > 0) "%.3f".format(khz / 1000.0) else status.freq,
            inDb = inDb.toInt(),
            inLevel = level(inDb),
            outDb = outDb.toInt(),
            outLevel = level(outDb),
            snrDb = j.optDouble("snr", 0.0).toInt(),
            queue = j.optInt("queue_out", 0),
            retry = j.optInt("retries", 0),
            occupancy = j.optInt("occupancy_pct", 0),
            hubUp = j.optBoolean("hub_ok", false),
            encryptAccepted = j.optBoolean("encrypt_accepted", status.encryptAccepted),
            encryptDefault = j.optBoolean("encrypt_default", status.encryptDefault),
            encryptChats = j.optJSONObject("encrypt_chats")?.let { o -> o.keys().asSequence().associateWith { o.optBoolean(it) } } ?: status.encryptChats,
            encryptSwaps = j.optJSONObject("encrypt_swaps")?.let { o ->
                o.keys().asSequence().associateWith { k ->
                    val v = o.getJSONObject(k)
                    KeySwap(v.optString("state"), v.optInt("tries"), v.optInt("of", 3), v.optLong("next_at"), v.optLong("since"))
                }
            } ?: emptyMap(),
        )
        onAir = if (j.optBoolean("ptt_on")) OnAir(lineId = -1, piece = 1, of = 1, seconds = 0, progress = 0f) else null
        // Only hard evidence: the Bluetooth socket this app holds, bytes it
        // actually passed, and the radio's own replies (0x02 ack, 0x09 TX echo).
        val now = android.os.SystemClock.elapsedRealtime()
        val fromRadio = link.bytesFromRadio
        if (fromRadio > lastFromRadio) { lastFromRadio = fromRadio; fromRadioAt = now }
        val frames = j.optJSONObject("bt_rx_frames")
        // 0x09 is the radio echoing what it transmits (HTCommander's notes); 0x02 acks go
        // the other way, so they prove nothing. Not yet seen from the VR-N76 on the G77.
        val confirms = frames?.optLong("0x09") ?: 0
        if (confirms > lastConfirms) { lastConfirms = confirms; confirmAt = now }
        val keyAsked = j.optBoolean("ptt_on")
        val open = link.open && j.optBoolean("tnc_ok")
        val quietS = if (fromRadioAt > 0) (now - fromRadioAt) / 1000 else -1
        hearing = open && quietS in 0..5
        val reason = j.optString("tnc").ifEmpty { link.log().lastOrNull().orEmpty() }
        headline = when {
            !open -> "NOT LINKED" to reason.ifEmpty { "the station has not reached the radio" }
            keyAsked && now - confirmAt < 3000 -> "TRANSMITTING" to "the radio is confirming the audio it keys"
            keyAsked -> "SENDING TO RADIO" to "audio is going to the radio; check its TX light, it sends no TX echo"
            quietS < 0 -> "CHANNEL OPEN" to "nothing has come from the radio yet (no audio, no replies)"
            quietS <= 5 -> "LINKED" to "the radio is sending audio now"
            else -> "LINKED, RADIO QUIET" to "last audio from the radio ${quietS} s ago"
        }
        status = status.copy(radioUp = open, radioNote = headline.first.lowercase())
        val mine = chats.values.flatten().count { it.mine }
        val theirs = chats.values.flatten().count { !it.mine && it.kind == LineKind.Message }
        facts = listOf(
            "Bluetooth channel" to if (link.open) "open (${link.radio?.name})" else "closed",
            "Bytes from radio" to "%,d".format(fromRadio) + if (quietS in 0..5) " · arriving now" else "",
            "Bytes to radio" to "%,d".format(link.bytesToRadio),
            "TX echoes from radio" to "$confirms",
            "Key asked by modem73" to if (keyAsked) "yes, now" else "no",
            "SBC errors" to "${j.optLong("sbc_decode_errors", 0)}",
            "IN / OUT" to "%.1f / %.1f dB".format(j.optDouble("audio_in_db", -90.0), j.optDouble("audio_out_db", -90.0)),
            "modem73" to j.optString("modem_down").ifEmpty {
                j.optString("preset_running").takeIf { it.isNotEmpty() }?.let { "running ($it)" } ?: "not running yet"
            },
            "Preset · frequency" to j.optString("preset") + " · " + if (khz > 0) "%.3f MHz".format(khz / 1000.0) else "not set",
            "Last decode SNR" to if (j.optLong("snr_ts", 0) > 0) "%.1f dB".format(j.optDouble("snr", 0.0)) else "nothing decoded yet",
            "Waiting to send" to "${j.optInt("queue_out", 0)}",
            "Your lines / lines heard" to "$mine / $theirs",
            "Heard on air with a locator" to airGrids.values.joinToString(" ") { it.call }.ifEmpty { "none yet" },
            "Network map" to netNote,
        )
        lastStatusJson = j.toString(1)
        val heardRows = j.optJSONArray("heard").objects()
        heardAll = heardRows.map(LiveJson::heard).sortedByDescending { it.lastHeard }
        // Keep each locator heard; a later frame without one only moves its time.
        airGrids = heardAll.fold(airGrids) { known, h ->
            val key = h.call.uppercase()
            val was = known[key]
            when {
                h.grid.isNotEmpty() -> known + (key to h)
                was != null -> known + (key to was.copy(lastHeard = h.lastHeard, snr = h.snr ?: was.snr, medium = h.medium))
                else -> known
            }
        }
        heard = heardRows.mapNotNull { h ->
            h.optDouble("snr").takeIf { !it.isNaN() }?.let { Heard(h.optString("callsign"), it.toInt()) }
        }
        lastHeard = heardRows.maxByOrNull { it.optLong("last_heard") }?.let { h ->
            val ago = System.currentTimeMillis() / 1000 - h.optLong("last_heard")
            h.optString("callsign") + " · " + when {
                h.optLong("last_heard") <= 0 -> "heard"
                ago < 60 -> "just now"
                ago < 3600 -> "${ago / 60} min ago"
                else -> "${ago / 3600} h ago"
            }
        } ?: "nobody yet"
    }

    private fun applyChat(j: JSONObject) {
        val convs = j.optJSONArray("convs").objects()
        chats = convs.associate { c -> c.optString("id") to c.optJSONArray("lines").objects().map(::line) }
        val names = (listOf("#bulletin") + convs.map { it.optString("id") }).distinct()
        val unread = names.associateWith { noteUnread(it, chats[it].orEmpty()) }
        channels = names.map { n ->
            val last = chats[n]?.lastOrNull()
            Channel(
                n,
                if (n.startsWith("#")) ChannelKind.Room else ChannelKind.Direct,
                last?.let { if (it.mine) "You: ${it.text}" else if (n.startsWith("#")) "${it.from}: ${it.text}" else it.text }.orEmpty(),
                last?.time.orEmpty(),
                unread[n] ?: 0,
            )
        }
        watchReports()
    }

    // ---- Unread lines and notifications ----

    /** The chat open on screen now, or null (set by the chat screen). */
    var viewing: String? = null
    /** Per chat: the stamp of the newest line read, and of the newest line notified. Kept across restarts. */
    private val seen = context.getSharedPreferences("chat_seen", Context.MODE_PRIVATE)
    /** Notifications showing now, so reading one clears it (and nothing else is cleared). */
    private val chatShown = mutableSetOf<String>()
    private val mailShown = mutableSetOf<String>()
    /** A chat seen for the first time counts lines from before this start as read. */
    private val startStamp = java.text.SimpleDateFormat("yyyy-MM-dd HH:mm:ss", java.util.Locale.UK).format(java.util.Date())

    /**
     * How many of [lines] in chat [name] are not read yet. A new one notifies,
     * as the desktop does: every direct message, and a room line that names
     * us or starts with "!". Nothing notifies for the chat open on screen.
     */
    private fun noteUnread(name: String, lines: List<Line>): Int {
        val theirs = lines.filter { !it.mine && it.kind == LineKind.Message && it.stamp.isNotEmpty() }
        val newest = theirs.maxOfOrNull { it.stamp } ?: return 0
        val readKey = "read:$name"
        if (!seen.contains(readKey)) seen.edit().putString(readKey, startStamp).apply()
        if (Station.visible && viewing == name) {
            if (seen.getString(readKey, "")!! < newest) seen.edit().putString(readKey, newest).apply()
            if (chatShown.remove(name)) Alerts.clearChat(context, name)
            return 0
        }
        val read = seen.getString(readKey, "")!!
        val fresh = theirs.filter { it.stamp > read }
        if (fresh.isEmpty()) {
            if (chatShown.remove(name)) Alerts.clearChat(context, name)
            return 0
        }
        val told = seen.getString("told:$name", "")!!
        val me = status.call.uppercase()
        val direct = !name.startsWith("#") && !name.startsWith("&")
        val ping = fresh.filter { it.stamp > told && (direct || it.text.startsWith("!") || me in it.text.uppercase()) }
        if (ping.isNotEmpty()) {
            val last = ping.last()
            Alerts.chat(context, name, fresh.size, last.from.ifEmpty { name }, last.text)
            chatShown += name
            seen.edit().putString("told:$name", newest).apply()
        }
        return fresh.size
    }

    /** New mail in the inbox notifies once; opening it clears that. */
    private fun noteMail(rows: List<LiveMail>) {
        val told = seen.getStringSet(MAIL_TOLD, null)
        if (told == null) {
            // First start with mail notifications: what is there already is not news.
            seen.edit().putStringSet(MAIL_TOLD, rows.map { it.id }.toSet()).apply()
            return
        }
        val now = told.toMutableSet()
        for (m in rows) {
            if (!m.unread) {
                if (mailShown.remove(m.id)) Alerts.clearMail(context, m.id)
                continue
            }
            if (m.id in now) continue
            Alerts.mail(context, m.id, m.from, m.subject)
            mailShown += m.id
            now += m.id
        }
        // Only ids still in the inbox are kept, so the set stays small.
        val keep = rows.map { it.id }.toSet()
        seen.edit().putStringSet(MAIL_TOLD, now.filter { it in keep }.toSet()).apply()
    }

    private fun line(l: JSONObject): Line {
        val snr = l.optDouble("snr").takeIf { !it.isNaN() }?.toInt()
        val via = l.optString("via")
        val ticks = l.optString("ticks")
        val raw = l.optString("text")
        // A file that came in: "📎 name (size) saved to PATH". Show the name, keep the path for Save.
        val saved = if (raw.startsWith("📎") && " saved to " in raw) raw.substringAfterLast(" saved to ").trim() else ""
        return Line(
            id = l.optLong("seq"),
            time = l.optString("when").takeLast(5),
            from = l.optString("nick"),
            text = if (saved.isNotEmpty()) raw.substringBeforeLast(" saved to ") else raw,
            mine = l.optBoolean("mine"),
            kind = if (l.optBoolean("sys")) LineKind.Note else LineKind.Message,
            via = when {
                via.isEmpty() -> null
                via == "rf" -> Via.Radio
                else -> Via.Internet
            },
            snrDb = snr,
            keyed = l.optInt("tries", 0),
            filePath = saved,
            progress = l.optString("progress"),
            partsFooter = l.optString("parts_footer").trim(),
            partsTone = l.optString("parts_tone"),
            partsLateAt = l.optLong("parts_late_at", 0),
            partsLateFooter = l.optString("parts_late_footer").trim(),
            partBlocks = if (l.optBoolean("mine")) l.optString("parts_blocks") else "",
            pending = l.optBoolean("pending"),
            stamp = l.optString("when"),
            mark = when {
                "[all]" in ticks -> Mark.AllMembers
                "[ok]" in ticks -> Mark.Delivered
                "[no]" in ticks -> Mark.Refused
                "[gw]" in ticks -> Mark.Gateway
                "[rl]" in ticks -> Mark.Relayed
                "[tx]" in ticks -> Mark.Sent
                "[..]" in ticks -> Mark.Queued
                else -> null
            },
        )
    }

    // ---- Mail, On air and files: the station's own loopback HTTP ----

    private fun call(method: String, path: String, body: String = ""): Pair<Int, String> =
        runCatching { stationCall(method, path, body).let { it.code.toInt() to it.body } }
            .getOrElse { 503 to (it.message ?: "$it") }

    /** Runs off the main thread; [done] gets the station's answer on the main thread. */
    private fun ask(method: String, path: String, body: String = "", done: (Int, String) -> Unit) {
        thread(name = "station-call", isDaemon = true) {
            val (code, text) = call(method, path, body)
            main.post { done(code, text) }
        }
    }

    /** The reason in an error reply, in plain words. */
    private fun why(code: Int, text: String): String =
        runCatching { JSONObject(text).optString("error") }.getOrNull()?.takeIf { it.isNotEmpty() }
            ?: text.ifEmpty { "the station answered $code" }

    private fun fetchMail() {
        val (c1, inboxJson) = call("GET", "/mail/list?folder=inbox")
        if (c1 != 200) return
        val out = call("GET", "/mail/list?folder=outbox").second
        val sent = call("GET", "/mail/list?folder=sent").second
        val wait = call("GET", "/mail/waiting").second
        val tab = call("GET", "/mail/tab").second
        fun rows(t: String) = runCatching { JSONArray(t).objects().map(LiveJson::mail) }.getOrDefault(emptyList())
        val i = rows(inboxJson).sortedByDescending { it.ts }
        val s = (rows(out) + rows(sent)).distinctBy { it.id }.sortedByDescending { it.ts }
        val w = runCatching { JSONArray(wait).objects().map(LiveJson::waiting) }.getOrDefault(emptyList())
        val t = runCatching { LiveJson.tab(JSONObject(tab)) }.getOrNull()
        main.post {
            inbox = i
            sentMail = s
            waitingMail = w
            if (t != null) mailTab = t
            noteMail(i)
        }
    }

    private var trafficLast = 0L

    /**
     * The network map's stations from the hub, the same list the website's
     * map draws (last 48 hours). Read only: nothing about this phone is sent.
     */
    private fun fetchNetwork() {
        val since = System.currentTimeMillis() / 1000 - NET_HOLD_S
        val at = java.text.SimpleDateFormat("HH:mm", java.util.Locale.UK).format(java.util.Date())
        val got = runCatching {
            val c = java.net.URL("$HUB_API/api/v1/nodes?heard_since=$since").openConnection() as java.net.HttpURLConnection
            c.connectTimeout = 8000
            c.readTimeout = 8000
            try { if (c.responseCode == 200) c.inputStream.bufferedReader().readText() else error("hub answered ${c.responseCode}") } finally { c.disconnect() }
        }
        val text = got.getOrElse { e -> main.post { netNote = "not read at $at: ${e.message ?: e}" }; return }
        val nodes = runCatching { JSONObject(text).optJSONArray("nodes").objects() }.getOrElse { main.post { netNote = "unreadable answer at $at" }; return }
        val list = nodes.mapNotNull { n ->
            val call = n.optString("callsign").ifEmpty { return@mapNotNull null }
            val grid = n.optString("grid").takeUnless { n.isNull("grid") }.orEmpty()
            val at = if (!n.isNull("lat") && !n.isNull("lon")) n.optDouble("lat") to n.optDouble("lon") else gridToLatLon(grid)
            val (lat, lon) = at ?: return@mapNotNull null
            if (lat.isNaN() || lon.isNaN()) return@mapNotNull null
            MapStation(
                call, lat, lon, Mode.entries.firstOrNull { it.id == n.optString("mode") } ?: Mode.Internet, grid,
                whenText(n.optLong("last_seen")), null, live = false,
            )
        }
        main.post {
            netStations = list
            netNote = "${list.size} with a locator at $at" + if (list.isNotEmpty()) ": " + list.take(8).joinToString(" ") { it.call } else ""
        }
    }

    private fun fetchTraffic() {
        val (code, text) = call("GET", "/traffic?since=$trafficLast")
        if (code != 200) return
        val j = runCatching { JSONObject(text) }.getOrNull() ?: return
        val rows = j.optJSONArray("rows").objects().map(LiveJson::traffic)
        trafficLast = j.optLong("last", trafficLast)
        if (rows.isEmpty()) return
        main.post { traffic = (rows.sortedByDescending { it.seq } + traffic).distinctBy { it.seq }.take(300) }
    }

    /** Open one mail (marks it read). */
    fun openMail(id: String, done: (LiveMail?) -> Unit) =
        ask("GET", "/mail/open?id=" + java.net.URLEncoder.encode(id, "UTF-8")) { code, text ->
            done(if (code == 200) runCatching { LiveJson.mail(JSONObject(text)) }.getOrNull() else null)
            thread(isDaemon = true) { fetchMail() }
        }

    /** Queue a mail; [files] are (name, bytes). The station shrinks pictures and says if it cannot go. */
    fun composeMail(to: String, subject: String, body: String, files: List<Pair<String, ByteArray>>, sealed: Boolean?, done: (Boolean) -> Unit) {
        val j = JSONObject().put("to", to.trim()).put("subject", subject).put("body", body)
            .put("files", JSONArray(files.map { (name, data) -> JSONObject().put("name", name).put("data", android.util.Base64.encodeToString(data, android.util.Base64.NO_WRAP)) }))
        // null follows the station's default; the padlock sets it for this mail.
        sealed?.let { j.put("sealed", it) }
        ask("POST", "/mail/compose", j.toString()) { code, text ->
            if (code == 200) { show("Queued. It goes out when the channel is clear."); thread(isDaemon = true) { fetchMail() } } else show(why(code, text))
            done(code == 200)
        }
    }

    /** Ask the gateway, over the radio, which mail is waiting (headers only). */
    fun checkMail() = ask("POST", "/mail/check", "{}") { code, text ->
        show(if (code == 200) "Asking the gateway over the radio what is waiting…" else why(code, text))
    }

    /** Pull waiting mail through the gateway. */
    fun getWaiting(ids: List<String>) = ask("POST", "/mail/get", JSONObject().put("ids", JSONArray(ids)).toString()) { code, text ->
        if (code == 200) {
            // The bar starts at once; the station's own progress takes over on the next read.
            val subject = waitingMail.firstOrNull { it.id in ids }?.subject.orEmpty()
            mailTab = mailTab.copy(getState = "asking", getGot = 0, getTotal = 0, getSubject = subject, getMailId = "")
            thread(isDaemon = true) { fetchMail() }
        } else show(why(code, text))
    }

    fun deleteLiveMail(id: String) = ask("POST", "/mail/delete", JSONObject().put("id", id).toString()) { code, text ->
        if (code == 200) { inbox = inbox.filterNot { it.id == id }; sentMail = sentMail.filterNot { it.id == id }; waitingMail = waitingMail.filterNot { it.id == id }; show("Deleted") } else show(why(code, text))
    }

    fun retryMail(id: String) = ask("POST", "/mail/retry", JSONObject().put("id", id).toString()) { code, text ->
        show(if (code == 200) "Trying again" else why(code, text))
    }

    fun cancelMail(id: String) = ask("POST", "/mail/cancel", JSONObject().put("id", id).toString()) { code, text ->
        show(if (code == 200) "Stopped" else why(code, text))
    }

    /**
     * Ask [to] how well it hears us, as the desktop's /report. Its answer, the
     * SNR it heard, comes back as a line in that chat.
     */
    fun askReport(to: String) {
        if (to in reportWaiting) return
        // Lines after this one are what the station did with the request.
        reportAsks[to] = ReportAsk(chats[to].orEmpty().maxOfOrNull { it.id } ?: 0L, android.os.SystemClock.elapsedRealtime())
        reportWaiting = reportAsks.keys.toSet()
        thread(isDaemon = true) {
            val err = runCatching { chatReport(to) }.getOrElse { it.message ?: "$it" }
            main.post {
                if (err != null) endReport(to, err)
                else show("Asked $to for a signal report. The answer comes back in this chat.")
            }
        }
    }

    /** A signal report asked of a station: the newest line in its chat then, and when (elapsed ms). */
    private class ReportAsk(val after: Long, val at: Long, var deliveredAt: Long = 0)

    private val reportAsks = mutableMapOf<String, ReportAsk>()

    /** Direct chats waiting for a signal report: the chat shows waiting dots where the answer will land. */
    var reportWaiting by mutableStateOf(emptySet<String>())
        private set

    private fun endReport(to: String, why: String = "") {
        reportAsks.remove(to)
        reportWaiting = reportAsks.keys.toSet()
        if (why.isNotEmpty()) show(why)
    }

    /**
     * Ends a wait only on what the station shows: the answer line from that
     * station, the station's refusal, or our request failing. With none of
     * these after a while it stops and says so (the far station answers once
     * every 5 minutes, and only with its automatic reports on).
     */
    private fun watchReports() {
        if (reportAsks.isEmpty()) return
        val now = android.os.SystemClock.elapsedRealtime()
        for ((to, ask) in reportAsks.toList()) {
            val after = chats[to].orEmpty().filter { it.id > ask.after }
            val request = after.lastOrNull { it.mine && it.text.startsWith("SNR?") }
            if (request?.mark == Mark.Delivered && ask.deliveredAt == 0L) ask.deliveredAt = now
            when {
                after.any { !it.mine && it.kind == LineKind.Message && it.text.startsWith("SNR") && !it.text.startsWith("SNR?") } -> endReport(to)
                after.any { it.kind == LineKind.Note && ("report request failed" in it.text || it.text.startsWith("usage: /report")) } -> endReport(to)
                request?.mark == Mark.Refused -> endReport(to)
                ask.deliveredAt > 0 && now - ask.deliveredAt > REPORT_AFTER_RECEIPT_MS ->
                    endReport(to, "$to got the request but sent no report. It answers once every 5 minutes, and only with automatic reports on.")
                now - ask.at > REPORT_WAIT_MS -> endReport(to, "No signal report from $to. If one comes later, it lands in this chat.")
            }
        }
    }

    /** Send a small file in a direct chat. */
    fun sendFile(to: String, name: String, data: ByteArray) {
        thread(isDaemon = true) {
            val err = runCatching { chatSendFile(to, name, data) }.getOrElse { it.message ?: "$it" }
            main.post { show(err ?: "Sending $name to $to") }
        }
    }

    /** Show a short note (the snackbar). */
    fun say(text: String) = show(text)

    /** The callsign and locator the station is running with (read once at start). */
    val runningCall = start.call
    val runningGrid = start.grid

    /** The user changed callsign or locator; the station uses it after a restart. */
    val restartNeeded: Boolean get() = status.call != runningCall || status.grid != runningGrid

    override fun update(change: (Status) -> Status) {
        val before = status
        status = change(status)
        // Saved the moment it changes, so setup and Settings never need a Save button.
        val prefs = context.getSharedPreferences(Station.PREFS, Context.MODE_PRIVATE).edit()
        if (status.call != before.call || status.grid != before.grid) {
            prefs.putString(Station.CALL, status.call.trim().uppercase()).putString(Station.GRID, status.grid.trim())
        }
        if (status.setUp != before.setUp) prefs.putBoolean(Station.SETUP_DONE, status.setUp)
        if (status.listenInBackground != before.listenInBackground) prefs.putBoolean(Station.LISTEN_BG, status.listenInBackground)
        prefs.apply()
    }

    override fun openChannel(name: String) {
        channel = name
    }

    override fun send(text: String) {
        val to = channel
        thread { chatSend(to, text)?.let { main.post { show(it) } } }
    }

    override fun removeChat(name: String) {
        if (name == "#bulletin") return
        // Off the list at once; the station's next snapshot agrees.
        channels = channels.filter { it.name != name }
        chats = chats - name
        val group = name.startsWith("#") || name.startsWith("&")
        thread(isDaemon = true) {
            val err = runCatching { chatRemove(name) }.getOrElse { it.message ?: "$it" }
            main.post { show(err?.let { "Not removed: $it" } ?: if (group) "Left $name" else "Deleted the chat with $name") }
        }
    }

    override fun clearChat(name: String) {
        chats = chats + (name to emptyList())
        channels = channels.map { if (it.name == name) it.copy(summary = "", time = "", unread = 0) else it }
        thread(isDaemon = true) {
            val err = runCatching { chatClear(name) }.getOrElse { it.message ?: "$it" }
            main.post { show(err?.let { "Not cleared: $it" } ?: "Cleared $name") }
        }
    }

    override fun encrypt(value: String) {
        status = status.withEncrypt(value)
        thread(isDaemon = true) {
            val err = runCatching { radioSetting("encrypt", value) }.getOrElse { it.message ?: "$it" }
            err?.let { main.post { show("Encryption not changed: $it") } }
        }
    }

    override fun stopTx() = show("Stop is not wired to the real radio yet")

    override fun undoQueued() = show("Undo is not wired to the real radio yet")

    /**
     * Settings → Frequency or Preset. The station uses it now and the app keeps
     * it for the next start. Bluetooth audio cannot tune the radio, so the
     * frequency is dialled on the radio by hand.
     */
    override fun tune(freq: String, emission: String, preset: String) {
        val p = if (preset in presetsAllowed) preset else status.preset
        context.getSharedPreferences(Station.PREFS, Context.MODE_PRIVATE).edit()
            .putString(Station.FREQ, freq).putString(Station.PRESET, p).apply()
        val freqChanged = freq != status.freq
        status = status.copy(freq = freq, preset = p)
        thread {
            val err = radioSetting("freq", freq) ?: radioSetting("preset", p)
            main.post {
                show(
                    when {
                        err != null -> "Saved for the next start. The station said: $err"
                        freqChanged -> "Now $freq MHz. Dial $freq on the ${status.rig} by hand."
                        else -> "Now running $p"
                    },
                )
            }
        }
    }

    override fun getMail(id: Long) = show(NO_MAIL)
    override fun readMail(id: Long) {}
    override fun sendMail(to: String, subject: String, body: String, attachment: Attachment?) = show(NO_MAIL)
    override fun deleteMail(id: Long) {}

    override fun dismissNote() {
        note = null
    }

    private fun show(text: String) {
        note = text
        main.removeCallbacksAndMessages(NOTE)
        main.postAtTime({ note = null }, NOTE, android.os.SystemClock.uptimeMillis() + 4000)
    }

    companion object {
        private const val TAG = "LiveRadio"
        private const val POLL_MS = 500L
        private const val MAIL_TOLD = "mail_told"
        /** How long to wait for a signal report at most, and after the request's receipt came back. */
        private const val REPORT_WAIT_MS = 5 * 60_000L
        private const val REPORT_AFTER_RECEIPT_MS = 2 * 60_000L
        /** The network map is read once a minute (every 120 polls). */
        private const val NET_EVERY = 120
        /** As the website's map: stations seen in the last 48 hours. */
        private const val NET_HOLD_S = 48 * 3600L
        /** The public hub the website's map reads. */
        private const val HUB_API = "https://hub.weechatradio.com"
        private val NOTE = Any()
        private const val NO_MAIL = "Mail is not on the real radio yet"
        /** The preset in use before vhf-fast was switched on, to go back to. */
        private const val BT_FAST_BEFORE = "bt_vhf_fast_before"
        /** Presets that survive the radio's Bluetooth audio (wcr btaudio::preset_allowed). */
        val BT_PRESETS = setOf("vhf-fm", "hf-poor", "hf-weak", "hf-deep")

        private fun khz(mhz: String) = ((mhz.toDoubleOrNull() ?: 0.0) * 1000).toInt()

        /** dBFS to the 0..1 meter: -60 dB is empty, 0 dB full. */
        private fun level(db: Double) = ((db + 60) / 60).coerceIn(0.0, 1.0).toFloat()

    }
}
