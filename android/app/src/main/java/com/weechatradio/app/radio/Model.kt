package com.weechatradio.app.radio

/** Station mode, as on the desktop. Colours live in ui/theme ModeColors. */
enum class Mode(val id: String, val words: String) {
    Internet("internet", "chat over the hub, no radio"),
    InternetRadio("internet-radio", "radio + hub gateway"),
    Radio("radio", "radio only, nothing forwarded"),
    RadioPlus("radio-plus", "radio, a gateway may carry mail"),
}

/** How the phone reaches the radio (setup step 1). */
enum class Link(val label: String) {
    /** VR-N76, UV-PRO, GA-5WB, VR-N7600: the radio does audio and PTT. */
    Bluetooth("Bluetooth"),
    /** Digirig or a USB sound card, PTT by CAT, VOX or RTS. */
    Usb("USB cable"),
    InternetOnly("No radio, internet only"),
}

/** What runs over the Bluetooth link (setup step 1b). */
enum class BtAudio(val label: String) {
    /** Radio audio into modem73 on the phone. */
    Modem73("modem73"),
    /** The radio's own KISS TNC, afsk-1200 only. */
    Tnc1200("TNC 1200"),
    /** Any radio paired as a Bluetooth headset, keyed by its own VOX. */
    HeadsetVox("Headset VOX"),
}

/** How a USB-cabled radio is keyed. */
enum class Ptt { CAT, VOX, RTS }

/** How a line reached us. */
enum class Via { Radio, Internet }

/** The receipt marks of a line (see the "What the marks mean" sheet). */
enum class Mark { Queued, Sent, Relayed, Gateway, Delivered, AllMembers, Refused }

enum class LineKind { Message, Day, Note, Rest }

data class Line(
    val id: Long,
    val time: String = "",
    val from: String = "",
    val text: String,
    val mine: Boolean = false,
    val kind: LineKind = LineKind.Message,
    val via: Via? = null,
    val snrDb: Int? = null,
    /** Times it was keyed (×1, ×2); 0 = not yet. */
    val keyed: Int = 0,
    val mark: Mark? = null,
    /** Pieces of one long message on the air, and how many of them arrived. */
    val pieces: Int = 1,
    val piecesHeard: Int = pieces,
    /** While keying: the piece on the air now (1-based), 0 = not on air. */
    val sendingPiece: Int = 0,
    /** A file that came in on this line: where the station saved it. */
    val filePath: String = "",
    /** A file on its way, as the station draws it: "[████░░░░] 3/15". */
    val progress: String = "",
    /**
     * A long message sent or received as pieces, as the station words it
     * (#365): footer such as "1 of 3 parts confirmed" or "⋯ more coming ·
     * 1/3 received", and its tone: "progress", "done" or "missing".
     */
    val partsFooter: String = "",
    val partsTone: String = "",
    /** While pieces are still coming: when (unix seconds) the line counts as incomplete, and the footer it then reads. */
    val partsLateAt: Long = 0,
    val partsLateFooter: String = "",
    /** Our own long message (#403): one letter per piece. q not on the air yet, s on the air, a receipt back, f failed. */
    val partBlocks: String = "",
    /** Our own line still waiting for its receipt (#403). */
    val pending: Boolean = false,
    /** When it was sent or heard, "2026-11-28 17:24:46" (the station's clock), for unread counts. */
    val stamp: String = "",
)

enum class ChannelKind { Room, Closed, Direct }

data class Channel(
    val name: String,
    val kind: ChannelKind,
    val summary: String,
    val time: String,
    val unread: Int = 0,
)

data class Heard(val call: String, val snrDb: Int)

/** A station on the live map: where it is, its mode, and when and how we last heard it. */
data class MapStation(
    val call: String,
    val lat: Double,
    val lon: Double,
    val mode: Mode,
    val place: String,
    /** "22:52"; empty if never heard. */
    val lastHeard: String,
    /** SNR when heard by radio; null when only seen through the hub. */
    val snrDb: Int?,
    /** Heard by radio in the last 30 min: drawn with a live line to us. */
    val live: Boolean,
)

enum class Folder { Inbox, Outbox, Sent }

data class Attachment(val name: String, val size: String)

data class Mail(
    val id: Long,
    val folder: Folder,
    /** From (Inbox) or to (Outbox, Sent). */
    val peer: String,
    val subject: String,
    val body: String = "",
    val time: String,
    /** Long form for the open mail, e.g. "Today 22:40". */
    val day: String = time,
    val unread: Boolean = false,
    val attachment: Attachment? = null,
    /** Only the header has come over the air; Get pulls the body through the gateway. */
    val waiting: Boolean = false,
    val waitingSize: String = "",
    /** Sent mail: delivered, and the steps it took (local time, what happened). */
    val delivered: Boolean = false,
    val journey: List<Pair<String, String>> = emptyList(),
)

enum class FrameKind(val words: String) { Bulletin("bulletin"), Receipt("receipt"), Mail("mail"), Direct("dm") }

/** One frame heard or sent, for the read-only "On the air" list. */
data class Frame(
    val time: String,
    val kind: FrameKind,
    val route: String,
    val snrDb: Int?,
    val via: String,
    val text: String = "",
    val sent: Boolean = false,
)

/** A message being keyed right now. */
data class OnAir(val lineId: Long, val piece: Int, val of: Int, val seconds: Int, val progress: Float)

data class Status(
    val call: String = "M7TJF",
    val grid: String = "IO81UF",
    val mode: Mode = Mode.RadioPlus,
    val link: Link = Link.Usb,
    val btAudio: BtAudio = BtAudio.Modem73,
    val ptt: Ptt = Ptt.CAT,
    /** "Digirig Mini" or "VR-N76". */
    val rig: String = "Digirig Mini",
    val btAddress: String = "38:D2:00:01:03:49",
    val preset: String = "vhf-fast",
    val freq: String = "433.625",
    val emission: String = "NFM",
    val power: String = "5 W",
    /** 0..1 and dB, as the meters show them. */
    val inLevel: Float = 0.52f,
    val inDb: Int = -18,
    val outLevel: Float = 0.42f,
    val outDb: Int = -14,
    /** The OUT level set in setup, in dB. */
    val outSetDb: Float = -6.0f,
    val snrDb: Int = 11,
    val occupancy: Int = 18,
    val queue: Int = 1,
    val air: Int = 0,
    val retry: Int = 0,
    val beacon: String = "in 4 min",
    val hold: String = "retry in 9 s",
    val hubUp: Boolean = true,
    /** Mail gateway strength, 0..3 bars. */
    val mailGwBars: Int = 3,
    val gateway: String = "M7TJF",
    val gatewayPlace: String = "Pi, Frome",
    val gps: String = "51.2308, -2.3207 · fix · 9 sats",
    val phoneBattery: Int = 78,
    /** The radio's battery, when the radio tells us. null shows a dash. */
    val radioBattery: Int? = null,
    val listenInBackground: Boolean = true,
    /** False after Stop in the notification. */
    val listening: Boolean = true,
    /** Alerts muted from the notification. */
    val muted: Boolean = false,
    val showSnr: Boolean = true,
    val copyTo: String = "me@example.com",
    val copyToConfirmed: Boolean = true,
    val txDuty: String = "handheld",
    val setUp: Boolean = true,
    /** The real station: is the radio's audio channel open, and if not, what the core says. */
    val radioUp: Boolean = true,
    val radioNote: String = "",
    /** True when the real station runs (Phase 0); false on the simulated radio. */
    val real: Boolean = false,
    /** Encryption (2026-12): the licence warning accepted, the default, and each direct chat's padlock. */
    val encryptAccepted: Boolean = false,
    val encryptDefault: Boolean = false,
    val encryptChats: Map<String, Boolean> = emptyMap(),
    /** Key swaps under way, failed or just proven, by callsign: that chat is locked (2026-12-07). */
    val encryptSwaps: Map<String, KeySwap> = emptyMap(),
) {
    /** Whether a direct line to [call] goes encrypted (the padlock is closed). */
    fun sealedFor(call: String): Boolean = encryptAccepted && (encryptChats[call.uppercase()] ?: encryptDefault)
    /** The key swap with [call] the lock bar shows, if any. */
    fun swapFor(call: String): KeySwap? = encryptSwaps[call.uppercase()]
    val mailAddress: String get() = "$call@mail.weechatradio.com"
    val linked: Boolean get() = link != Link.InternetOnly
}

/**
 * Where a key swap with one station stands (wcr sealing::SwapView): "asking" (our ask is going
 * out), "waiting" (sent, no answer yet), "proven" (their key came, the chat unlocks) or "failed".
 */
data class KeySwap(
    val state: String,
    val tries: Int,
    val of: Int = 3,
    /** When the next try goes, while waiting (unix seconds). */
    val nextAt: Long = 0,
    /** When this state began; for "waiting", when the last ask went. */
    val since: Long = 0,
) {
    val busy: Boolean get() = state == "asking" || state == "waiting"
}
