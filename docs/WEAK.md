On the web: https://weechatradio.com/docs/weak.html

# Weak signals

Chat still works when the path is noisy, fading, or barely above the noise. You pick a slower preset; the program retries and steps down if the other station does not acknowledge.

You do not need to understand the radio maths. Upgrade every station to this build first, because older nodes use a different packet layout.

## What you need

- This build of `wcr` (v1.0.16). The hub speaks protocol version 2
- A radio path already working on a clear signal (see radio setup)
- For HF: start with `hf-poor`. Drop to `hf-weak` or `hf-deep` only if frames keep failing

## Presets

Switch with `/radio preset <name>` or `/preset <name>` in the window.

**First mode** is what the status bar **TX** field shows on the first key-up. A missed ACK steps down that list and stops at the last one.

| Preset | First mode | If it retries | Use when |
|--------|------------|---------------|----------|
| `vhf-fast` | OFDM QAM16 1/2 | QPSK 1/2, RDM-1200S, RDM-600S | Local 2 m / 70 cm FM, a strong signal with no hiss. Chat lines and receipts go in about 1 s frames, mail about twice as fast as `vhf-fm`. On Bluetooth radios only with the experimental setting (untested) |
| `vhf-fm` | OFDM QPSK 1/2 | RDM-1200S, RDM-600S, RDM-300S | Local VHF/UHF FM, a clean signal |
| `hf-good` | OFDM QPSK 1/2 | RDM-1200S, RDM-600S, RDM-300S | Steady HF SSB |
| `hf-poor` | RDM-600S | RDM-300S, then MFSK-32R | Fading HF / NVIS (the usual HF calling preset) |
| `hf-weak` | RDM-300S | MFSK-32R | The other station is faint |
| `hf-deep` | MFSK-32R | Stays on MFSK-32R | Last resort. Very slow. Short messages only |
| `vox-safe` | RDM-600S | Stays on RDM-600S | Any radio keyed by VOX. Long lead so the radio is keyed before data |

The receiver hears all of these at once. You can send `hf-weak` while they are still set to `hf-poor`.

## What the program does for you

1. If nobody ACKs your message, it sends it again (three tries by default).
2. Each retry uses a slower, tougher waveform. The status bar **TX** field shows the current one (for example `RDM-300S`).
3. **RETRY** counts how many extra sends have gone out.
4. When an ACK comes back, it includes how strong they heard you. A good report steps the waveform back up.
5. Lines that start with `!!` (emergency) go out twice, a moment apart, so a fade is less likely to take both.
6. Group chat on HF is split into pieces. Any two of three pieces rebuild the message. If several internet gateways each hear a different piece, the hub stitches them.
7. If the frequency is already busy, the program waits for a gap (status bar **PTT** reads `wait`). A station's first three beacons go about a minute apart, then one every 5 minutes. A beacon that falls due waits until an exchange in progress is over (a line and its receipt, a mail and its acceptance), for one exchange at most, and high occupancy holds it only while frames are being decoded. Lines you send in the first `rf.startup_hold_s` seconds after start (120) wait until another station has been heard (not on VOX, which sends no beacons). The beacon countdown shows the time until the next beacon, `after exchange` while it waits, `pending` until it reaches the modem, and `busy` while a decoded frame is still fresh. A beacon goes ahead of this station's own queued lines. Group ACKs and retries are staggered so they do not all key at once. An ACK still goes out after about 3 seconds if the channel never goes quiet. Chat and relays wait up to 15 seconds. `[rl]` does not stop the retries; only an ACK does. When the retries are used up the line waits two more intervals, then shows `[no]`. A line a relay was heard carrying stays `[rl]` until its receipt or it is an hour old. A later ACK can still move `[no]` to `[ok]`. `#bulletin` stops at `[ok]`.

## Busy channel

modem73 carrier-sense is on for every preset. On top of that, `wcr` keeps a single air queue: one frame (or fragment burst) at a time, emergency first, then ACKs, then your chat, then relays, then beacons.

**OCC** in the station panel is channel occupancy 0–100. **wait** means a frame is queued until the channel is idle. After the defer cap it is handed to the modem anyway: 3 seconds for an emergency or an ACK (`emergency_max_defer_ms`), 15 seconds for chat and relays (`max_defer_ms`). While it waits, it backs off one slot at a time. An ACK does not sit behind the other queued frames. When the 3 seconds are up, that ACK is keyed with the modem's carrier sense off even if this station has not decoded a frame. Frames already queued at the modem go first, and carrier sense is turned back on once the ACK has left the queue. If the modem reports undecodable noise, carrier sense is turned off for that ACK immediately. It stays on while a frame from another station is being received. Chat and relays can still be held by a carrier the modem hears.

## Steps (HF fading)

1. Confirm audio is **good**, not **low** or **hot**. Distortion is worse than a weak but clean signal.
2. Set a starting preset:

   ```
   /radio preset hf-poor
   ```

3. Send a short test to a station you can already hear, or to `#bulletin`.
4. Watch the status bar. If **RETRY** climbs, **TX** steps down the list in the table above (on `hf-poor` that is RDM-600S → RDM-300S → MFSK-32R). Leave it.
5. If nothing decodes after several tries, set `hf-weak` yourself, then `hf-deep` for a one-line check.

## Knobs in `wcr.toml`

```
[rf]
max_retries = 3       # extra sends. [x4] is the last copy, then two waits before [no]
frag_k = 2            # pieces of data
frag_m = 1            # spare pieces; any 2 of 3 rebuild the message
emergency_dup_ms = 400
csma = true
slot_ms = 100
quiet_ms = 300
max_defer_ms = 15000
emergency_max_defer_ms = 3000
turnaround_ms = 250
congested_pct = 60
ack_dither_ms = 800
beacon_jitter_s = 15
retry_jitter = true   # routine waits 45s, 90s, 180s, then 360s twice before [no], each × 0.75–1.25
startup_hold_s = 120  # own lines wait until another station is heard. 0 sends at once. None on VOX
outbound_max_age_secs = 3600  # older unacked outbound is [no], including after restart
```

## How you know it worked

- A faint station's callsign appears in **HEARD** with a low or negative SNR.
- Your line gets `[tx]` then `[ok]` (delivered), even if **RETRY** was 1 or 2 first.
- **TX** may show a slower mode than your preset. That is expected on a rough path.
- On a busy frequency, **OCC** climbs and **PTT** may show `wait` instead of `idle`. That is the air queue holding your frame.

## Upgrade note

This hub build speaks protocol version 2 on radio and on the internet. Version 1 frames are still decoded. New frames are smaller. Every station that wants to talk to this hub over radio should run this build.

How this sits next to JS8, FT8, Olivia, and APRS: https://weechatradio.com/docs/compare.html (offline: `wcr help compare`).
