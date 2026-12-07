// SPDX-License-Identifier: Apache-2.0
// Station view: one poll of /api/gateway every few seconds, the traffic
// monitor, the health card and the waterfall, drawn as plain text.
"use strict";

const POLL_MS = 3000;
const $ = (id) => document.getElementById(id);

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

// "Open a private chat with CALL?" with Open and Cancel (#403). Esc or a
// click on Cancel leaves things as they are.
function askChat(call, onOpen) {
  const d = el("dialog", "ask");
  d.setAttribute("aria-label", "Open a private chat");
  d.append(el("p", "", `Open a private chat with ${call}?`));
  const row = el("div", "row");
  const open = el("button", "primary", "Open");
  open.type = "button";
  const cancel = el("button", "quiet", "Cancel");
  cancel.type = "button";
  open.onclick = () => { d.close(); onOpen(); };
  cancel.onclick = () => d.close();
  d.addEventListener("close", () => d.remove());
  row.append(open, cancel);
  d.append(row);
  document.body.append(d);
  d.showModal();
  open.focus();
}

function ago(secs) {
  if (secs < 60) return `${secs}s`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m`;
  if (secs < 86400) return `${Math.floor(secs / 3600)}h ${Math.floor((secs % 3600) / 60)}m`;
  return `${Math.floor(secs / 86400)}d ${Math.floor((secs % 86400) / 3600)}h`;
}

// "inet" is the wire word; people read "internet" everywhere else.
function medium(m) {
  return m === "inet" ? "internet" : m;
}

function plural(n, word) {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

function clock(ts, secs) {
  if (!ts) return "";
  const d = new Date(ts * 1000);
  const opt = { hour: "2-digit", minute: "2-digit", hour12: false };
  if (secs) opt.second = "2-digit";
  const time = d.toLocaleTimeString([], opt);
  if (d.toDateString() === new Date().toDateString()) return time;
  return `${d.toLocaleDateString([], { day: "numeric", month: "short" })} ${time}`;
}

function light(label, state) {
  const word = state === true ? "up" : state === false ? "down" : "idle";
  return el("span", `light ${word}`, label);
}

function fill(list, items, draw, none) {
  list.replaceChildren();
  if (!items.length) {
    list.append(el("li", "empty", none));
    return;
  }
  for (const item of items) list.append(draw(item));
}

function mailRow(m) {
  const li = el("li");
  const st = m.status || {};
  const chip = el("span", `chip ${st.key || "queued"}`, st.label || "?");
  chip.title = st.reason || st.line || "";
  chip.setAttribute("aria-label", `${st.mark || ""} ${st.label || ""}`.trim());
  const what = el("span", "what");
  const via = (m.via || []).at(-1);
  const hop = via ? ` · via ${via.gateway}` : "";
  what.append(el("span", "subject", m.subject || "(no subject)"), el("span", "who", `${m.from} → ${m.to}${hop}`));
  what.title = `${m.subject}\n${m.from} → ${m.to}${st.reason ? `\n${st.reason}` : ""}`;
  li.append(el("span", "when", clock(m.ts)), what, chip);
  return li;
}

// ---------- 1. Status ----------

// The node sets audio_label to "no modem" or "no audio" while modem73 is not
// running or has no sound card, and to a level (or "—") once it is attached.
function radioUp(s) {
  if (s.tnc) return !!s.tnc_ok;
  return !["", "no modem", "no audio"].includes(s.audio_label || "");
}

function drawStatus(d) {
  const s = d.status || {};
  const running = d.station.running;
  const radio = running && s.mode && s.mode !== "internet";
  const line = $("state-line");
  let state = "Stopped", cls = "down", sub = setFreq ? `Set to ${setFreq}. Press Start to go on air.` : "Press Start to go on air.";
  // The desktop app's "Web page" option: the app runs the station, so the
  // page only looks. Start, Stop, settings and updates stay in the app.
  const byApp = !!d.run_by_app;
  if (byApp) sub = "Start it in the desktop app.";
  if (running && !d.answering) {
    state = "Starting…"; cls = "idle"; sub = "The station is not answering yet.";
  } else if (running && radio && !radioUp(s)) {
    state = "Radio not ready"; cls = "down"; sub = s.tnc || "The modem is not running. See Diagnostics.";
  } else if (running) {
    state = radio ? "On the air" : "Online";
    cls = "up";
    sub = [s.frequency && `${s.frequency}${s.band ? ` · ${s.band}` : ""}`, s.mode, !byApp && `up ${ago(d.station.uptime_secs)}`].filter(Boolean).join(" · ");
  }
  line.textContent = state;
  line.className = `state ${cls}`;
  $("state-sub").textContent = sub;
  $("start").hidden = running || byApp;
  $("stop").hidden = !running || byApp;
  document.querySelector(".hero-top .actions").hidden = byApp;
  $("settings-box").hidden = byApp;
  $("sw-card").hidden = byApp;
  $("by-app").hidden = !byApp;
  $("start").disabled = $("stop").disabled = false;
  $("lights").replaceChildren(
    light("internet", d.internet),
    light("hub", running ? !!s.hub_ok : null),
    // Internet mode has no radio, so the light stays grey.
    light("radio", radio ? radioUp(s) : null),
  );
  const facts = [];
  if (running) {
    // #334: the dial shows here even while the radio is not ready.
    if (s.frequency) facts.push(["dial", `${s.frequency}${s.band ? ` · ${s.band}` : ""}${s.freq_source === "rig" ? " (CAT)" : ""}`]);
    if (s.preset) {
      // #365 rc4: show the preset modem73 really runs. The station restarts
      // modem73 itself; only a failed restart asks for a stop and start.
      const live = s.preset_running || s.preset;
      const moving = live !== s.preset ? ` for ${s.preset}` : "";
      const pending = s.modem_restart_failed
        ? ` · modem restart failed: stop and start to apply${moving ? ` ${s.preset}` : ""}`
        : (moving || s.modem_restart_pending) ? ` · restarting modem${moving}…` : "";
      facts.push(["preset", `${live}${s.tx_rung ? ` · now ${s.tx_rung}` : ""}${pending}`]);
    }
    const modem = s.tnc || (s.modem73 ? `modem73 ${s.modem73}` : "");
    if (modem) facts.push(["modem", modem]);
    if (s.relayed) facts.push(["relayed on air", `${plural(s.relayed, "frame")}, ${plural(s.relayed_unique, "message")}`]);
    // #272: a mail-only gateway says so where the operator looks first.
    if (s.gateway_mode === "mail-only") facts.push(["gateway", "mail only: chat is heard, not relayed"]);
  }
  if (d.station.restarts) facts.push(["restarts", String(d.station.restarts)]);
  if (d.station.last_exit) facts.push(["last stop", d.station.last_exit]);
  const dl = $("facts");
  dl.replaceChildren();
  for (const [k, v] of facts) dl.append(el("dt", "", k), el("dd", "", v));
  dl.hidden = !facts.length;
}

// ---------- 2. Levels ----------

// Shown for a station with a sound-card or Bluetooth audio modem (not
// internet-only, not a radio with its own TNC). With Bluetooth audio `tnc`
// names the radio link, so the test is the PTT, not `tnc` (QA #284).
const METER_MIN = -60;
const pctOf = (db) => Math.max(0, Math.min(100, ((db - METER_MIN) * 100) / -METER_MIN));
function drawRadio(running, s) {
  const want = !!(running && s.mode && s.mode !== "internet" && s.ptt !== "tnc");
  $("radio-card").hidden = !want;
  wfOn = want && !!s.modem73;
  $("wf-box").hidden = !wfOn;
  if (!want) return;
  drawMeter(s);
  drawSliders(s);
}

// The green zone: -45..-12 dBFS on FM (sync busy test). With the level
// busy test (HF) idle noise must also sit 3 dB under the threshold.
function zones(s) {
  if (s.csma_mode === "level" && typeof s.csma_threshold_db === "number") {
    return { low: -55, good: Math.min(-12, s.csma_threshold_db - 3), high: -12 };
  }
  return { low: -45, good: -12, high: -12 };
}

function drawMeter(s) {
  const z = zones(s);
  const [a, b, c] = [pctOf(z.low), pctOf(z.good), pctOf(z.high)];
  // CSSOM, not a style attribute: the CSP allows this.
  $("lv-zones").style.background = `linear-gradient(90deg, var(--meter-low) 0 ${a}%, var(--meter-good) ${a}% ${b}%, var(--meter-busy) ${b}% ${c}%, var(--meter-high) ${c}% 100%)`;
  const word = s.audio_in_word || "";
  const measured = word !== "" && !["", "no modem", "no audio", "—"].includes(s.audio_label || "");
  const db = s.audio_in_db;
  $("lv-bar").style.width = measured ? `${pctOf(db)}%` : "0";
  $("lv-bar").className = `meter-bar ${word}`;
  $("lv-meter").setAttribute("aria-valuenow", measured ? String(Math.round(db)) : "");
  const peak = s.audio_in_peak_db;
  $("lv-peak").hidden = !(measured && typeof peak === "number");
  if (typeof peak === "number") $("lv-peak").style.left = `${pctOf(peak)}%`;
  const cls = { good: "up", low: "idle", high: "amber", noisy: "amber", clipping: "down" }[word] || "idle";
  const audio = s.audio_label || "";
  $("lv-word").className = `light ${cls}`;
  if (measured) {
    $("lv-word").textContent = word;
    const nums = [`${Math.round(db)} dBFS`];
    if (typeof peak === "number") nums.push(`peak ${Math.round(peak)}`);
    if (typeof s.audio_in_clip_pct === "number") nums.push(`${s.audio_in_clip_pct.toFixed(1)}% clipped`);
    if (typeof s.bt_rx_clip_pct === "number" && s.bt_rx_clip_pct > 0) nums.push(`${s.bt_rx_clip_pct.toFixed(1)}% clipped in the radio`);
    $("lv-nums").textContent = nums.join(" · ");
    $("lv-hint").textContent = s.audio_in_hint || "";
  } else {
    $("lv-word").textContent = audio && audio !== "—" ? audio : "not measured";
    $("lv-nums").textContent = "";
    $("lv-hint").textContent = audio === "—" ? "This modem73 does not report the level live." : "";
  }
  $("lv-hint").className = `lead ${cls}`;
  $("lv-busy").textContent = s.csma_mode === "sync"
    ? "Busy test: the station waits only for other data signals, so open-squelch hiss does not hold it back (FM)."
    : s.csma_mode === "level" ? `Busy test: any audio above ${Math.round(s.csma_threshold_db)} dBFS holds a send (HF), so idle noise must stay under it.` : "";
}

// A slider the operator touched is left alone until the station has
// answered with the new value (or 5 s pass).
const held = { rx: 0, tx: 0 };

// The RX slider moves in the control's own steps (#243: the Digirig's Mic
// moves 1.49 dB, the slider used to move 0.5 dB).
function drawSliders(s) {
  const g = s.rx_gain;
  const rx = $("rx-gain");
  $("rx-row").hidden = !g;
  if (g) {
    const step = g.step_db > 0 ? g.step_db : 0.5;
    rx.min = String(g.min_db);
    rx.max = String(g.max_db);
    rx.step = String(step);
    if (Date.now() > held.rx) rx.value = String(g.db);
    $("rx-out").textContent = `${(+rx.value).toFixed(1)} dB`;
    $("rx-note").textContent = g.kind === "bluetooth"
      ? "RX gain is wcr's gain on the radio's Bluetooth audio; the radio's volume knob does not change this audio. Leave it at 0 dB unless IN says too quiet. At squelch 0 the hiss reads loud; that is normal."
      : `RX gain is the sound card's ${g.control || "capture"} gain${g.agc === true ? " (automatic gain is on: moving the slider turns it off)" : ""}. If it is at its lowest and still clipping, turn the radio's volume down.`;
  } else {
    $("rx-note").textContent = s.rx_gain_note ? `RX gain: ${s.rx_gain_note}.` : "RX gain: use the radio's volume.";
  }
  const tx = $("tx-level");
  if (typeof s.tx_level_min_db === "number") tx.min = String(s.tx_level_min_db);
  if (Date.now() > held.tx) tx.value = String(typeof s.tx_level_db === "number" ? s.tx_level_db : 0);
  $("tx-out").textContent = `${(+tx.value).toFixed(1)} dB`;
}

async function sendLevel(what, input, knob) {
  held[knob] = Date.now() + 5000;
  $("action").textContent = "";
  try {
    const r = await fetch("/api/station/setting", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ what, value: String(input.value) }),
    });
    const d = await r.json().catch(() => ({}));
    if (!r.ok) $("action").textContent = d.error || `could not set ${what}`;
  } finally {
    setTimeout(poll, 600);
  }
}

$("rx-gain").addEventListener("input", (e) => { held.rx = Date.now() + 5000; $("rx-out").textContent = `${(+e.target.value).toFixed(1)} dB`; });
$("tx-level").addEventListener("input", (e) => { held.tx = Date.now() + 5000; $("tx-out").textContent = `${(+e.target.value).toFixed(1)} dB`; });
$("rx-gain").addEventListener("change", (e) => sendLevel("rx_gain", e.target, "rx"));
$("tx-level").addEventListener("change", (e) => sendLevel("tx_level", e.target, "tx"));

// ---------- Waterfall ----------

// One row from /api/spectrum every WF_MS while the page is visible and the
// station runs a sound-card modem. Nothing is asked while the page is
// hidden or closed, so modem73 stops collecting audio for it.
const WF_MS = 250;
// Colours follow the noise floor (#241, #243), the way WSJT-X and fldigi
// do: every radio at any volume shows its hiss dark blue and a signal
// bright. The floor is the median of the last WF_KEEP rows' medians across
// the modem's passband, so neither a long frame (bright rows) nor a gap in
// the audio (dark rows) moves it: QA #243 saw it jump -38 <-> -74 dB in a
// minute with a fast-falling tracker.
const WF_KEEP = 60;        // 15 s of rows
const WF_BELOW = 12;       // floor - 12 dB is black
const WF_SPAN = 48;        // floor + 36 dB is white
// black, dark blue (the floor), blue-violet, yellow, white
const WF_STOPS = [[0, [0, 0, 0]], [0.25, [26, 36, 98]], [0.45, [84, 62, 190]], [0.7, [255, 225, 77]], [1, [255, 255, 255]]];
let wfRows = [], wfFloor = null;
// The canvas spans 0–3 kHz of the radio's audio, at true positions.
const WF_MAX_HZ = 3000;
// Our TX row is painted only where the modem sends: OFDM 1500 ± 1200 Hz.
const WF_TX_LO = 300, WF_TX_HI = 2700;
const WF_TX_RGB = [255, 138, 77];
let wfOn = false, wfBusy = false, wfNoAudio = 0;

function median(v) {
  const s = v.slice().sort((a, b) => a - b);
  return s.length ? s[Math.floor(s.length / 2)] : null;
}

function wfTrack(bins, hzPerBin) {
  const lo = Math.floor(WF_TX_LO / hzPerBin), hi = Math.min(bins.length - 1, Math.ceil(WF_TX_HI / hzPerBin));
  const m = median(bins.slice(lo, hi + 1).filter((v) => typeof v === "number"));
  if (m === null) return;
  wfRows.push(m);
  if (wfRows.length > WF_KEEP) wfRows.shift();
  wfFloor = median(wfRows);
}

function wfColor(db) {
  const t = Math.max(0, Math.min(1, (db - (wfFloor - WF_BELOW)) / WF_SPAN));
  let i = 0;
  while (i < WF_STOPS.length - 2 && t > WF_STOPS[i + 1][0]) i++;
  const [t0, c0] = WF_STOPS[i], [t1, c1] = WF_STOPS[i + 1];
  const f = (t - t0) / (t1 - t0);
  return c0.map((c, k) => Math.round(c + (c1[k] - c) * f));
}

// One new row at the top. Column x shows the bin nearest its audio
// frequency, so 1000 Hz sits exactly a third of the way across.
function wfRow(bins, hzPerBin, tx) {
  const cv = $("wf");
  const w = Math.max(1, Math.round(cv.clientWidth * (window.devicePixelRatio || 1)));
  const h = cv.height;
  const g = cv.getContext("2d");
  if (cv.width !== w) {
    cv.width = w;
    // A fresh canvas is transparent: the card colour shows, not black rows.
  }
  g.drawImage(cv, 0, 0, w, h - 1, 0, 1, w, h - 1);
  const row = g.createImageData(w, 1);
  for (let x = 0; x < w; x++) {
    const hz = ((x + 0.5) * WF_MAX_HZ) / w;
    let rgb;
    if (tx) {
      rgb = hz >= WF_TX_LO && hz <= WF_TX_HI ? WF_TX_RGB : [0, 0, 0];
    } else {
      rgb = wfColor(bins[Math.min(bins.length - 1, Math.round(hz / hzPerBin))]);
    }
    row.data.set([rgb[0], rgb[1], rgb[2], 255], x * 4);
  }
  g.putImageData(row, 0, 0);
}

// A request that never answers would leave wfBusy set and the waterfall
// empty until a reload (#271, about 1 login in 60): give up after 2 s and
// let the next tick ask again.
const WF_TIMEOUT_MS = 2000;

async function wfTick() {
  if (!wfOn || wfBusy || document.hidden) return;
  wfBusy = true;
  try {
    const r = await fetch("/api/spectrum", { cache: "no-store", signal: AbortSignal.timeout(WF_TIMEOUT_MS) });
    if (r.status === 401) { location.href = "/login"; return; }
    const d = await r.json();
    const note = $("wf-note");
    wfNoAudio = d.why === "no audio" && !d.tx ? wfNoAudio + 1 : 0;
    if (d.tx) {
      // Only paint our TX once there is a picture to put it in.
      if (wfFloor !== null) wfRow([], 1, true);
      note.textContent = "transmitting";
    } else if (d.bins.length) {
      const hz = d.hz_per_bin || WF_MAX_HZ / d.bins.length;
      // A held row is the last good reading again, shown through a short
      // audio gap (#264): paint it, but do not count it into the floor twice.
      // A page that opens on a held row still needs a floor, or every row
      // paints black until a fresh one comes (#271).
      if (!d.held || wfFloor === null) wfTrack(d.bins, hz);
      wfRow(d.bins, hz, false);
      note.textContent = `noise floor ${Math.round(wfFloor)} dB`;
    } else if (d.why === "no audio") {
      // No new audio for over 2 s (the server holds the last row that
      // long): draw nothing rather than repeat it; say so after 1 s more.
      if (wfNoAudio >= 4) note.textContent = "no audio coming from the radio";
    } else {
      note.textContent = {
        "old modem": "needs the modem73 from wcr 1.0.7 or later",
        "no modem": "modem not answering",
        "stopped": "station stopped",
      }[d.why] || "starting…";
    }
  } catch (e) {
    // The main poll reports a lost connection.
  } finally {
    wfBusy = false;
  }
}

// ---------- 3. Traffic ----------

// The all-traffic monitor (#243): every frame heard or sent, newest first.
// Read only. Reply opens a direct chat with that station in the App; it
// never posts into the monitor or into anyone else's conversation.
const TRAFFIC_SHOW = 60;
const KIND_WORD = { dm: "DM", bulletin: "bulletin", group: "group", receipt: "receipt", beacon: "beacon", mail: "mail", status: "status", form: "form", checkin: "check-in", ping: "ping", have: "have", want: "want", file: "file" };
const FILTER = {
  all: () => true,
  chat: (r) => ["dm", "bulletin", "group", "form", "checkin", "status"].includes(r.kind),
  receipt: (r) => r.kind === "receipt",
  beacon: (r) => r.kind === "beacon",
  mail: (r) => r.kind === "mail",
};
let traffic = [], trafficLast = 0, trafficFilter = "all", trafficBusy = false, me = "";

function trafficRow(r) {
  const li = el("li", r.dir);
  li.append(el("span", "t-time", clock(r.ts, true)));
  li.append(el("span", `chip k-${r.kind}`, KIND_WORD[r.kind] || r.kind));
  const who = el("span", "t-who");
  // A frame we keyed is ours even when it names no sender (#266).
  who.append(document.createTextNode(r.from || (r.dir === "sent" && !r.relayed && me) || "?"));
  if (r.to) {
    who.append(el("span", "dir", " → "), document.createTextNode(r.to));
  }
  who.title = `${r.relayed ? `relayed by this station for ${r.from}` : r.dir === "sent" ? "sent by this station" : "heard"} · id ${r.id}`;
  li.append(who);
  const side = el("span", "t-side");
  if (typeof r.snr === "number") {
    side.append(el("span", r.snr >= 10 ? "up" : r.snr >= 6 ? "amber" : "down", `${r.snr.toFixed(0)} dB`));
  }
  side.append(document.createTextNode(r.via === "rf" ? (r.relayed ? "relayed rf" : r.dir === "sent" ? "sent rf" : "rf") : r.via === "inet" ? "internet" : r.via));
  // Reply to the other station: never us, never a room.
  const other = r.dir === "sent" ? r.to : r.from;
  const chatty = ["dm", "bulletin", "group", "checkin", "status", "form"].includes(r.kind);
  const station = r.dir === "sent" && r.kind !== "dm" ? "" : other;
  if (chatty && station && /^[A-Z0-9]{3,}(\/[A-Z0-9]+)?$/i.test(station) && station.toUpperCase() !== me.toUpperCase()) {
    const b = el("button", "link", "Reply");
    b.type = "button";
    b.title = `Open a direct chat with ${station} in the App`;
    b.onclick = () => { location.href = `/app#dm=${encodeURIComponent(station)}`; };
    side.append(b);
  }
  li.append(side);
  if (r.text) li.append(el("span", r.kind === "dm" || r.kind === "bulletin" || r.kind === "group" ? "t-text" : "t-text dim", r.text));
  return li;
}

function drawTraffic() {
  const rows = traffic.filter(FILTER[trafficFilter]).slice(-TRAFFIC_SHOW).reverse();
  const list = $("traffic");
  list.replaceChildren();
  if (!rows.length) {
    list.append(el("li", "empty", traffic.length ? "Nothing of this kind yet." : "Nothing heard or sent since the station started."));
  } else {
    for (const r of rows) list.append(trafficRow(r));
  }
  $("traffic-count").textContent = traffic.length ? `${traffic.length} frames` : "";
}

async function trafficTick() {
  if (trafficBusy || document.hidden) return;
  trafficBusy = true;
  try {
    const r = await fetch(`/api/traffic?since=${trafficLast}`, { cache: "no-store" });
    if (r.status === 401) { location.href = "/login"; return; }
    if (!r.ok) return;
    const d = await r.json();
    // The station restarted: its numbers start again.
    if (d.last < trafficLast) { traffic = []; trafficLast = 0; return; }
    if (d.rows.length) {
      traffic = traffic.concat(d.rows).slice(-400);
      trafficLast = d.last;
      drawTraffic();
    } else if (!traffic.length) {
      drawTraffic();
    }
  } catch (e) {
    // The main poll reports a lost connection.
  } finally {
    trafficBusy = false;
  }
}

for (const b of document.querySelectorAll(".filters button")) {
  b.addEventListener("click", () => {
    trafficFilter = b.dataset.f;
    for (const o of document.querySelectorAll(".filters button")) o.setAttribute("aria-pressed", String(o === b));
    drawTraffic();
  });
}

// ---------- Heard, mail ----------

const MAIL_FIRST = 5;

function drawLists(d) {
  const s = d.status || {};
  const running = d.station.running;
  const heard = (s.heard || []).slice().sort((a, b) => (b.last_heard || 0) - (a.last_heard || 0));
  fill($("heard"), heard, (h) => {
    const li = el("li");
    const age = h.last_heard ? ago(Math.max(0, d.now - h.last_heard)) : "";
    const what = el("span", "what");
    // The callsign asks to open a private chat with that station in the
    // app view (#403), the same as Reply on the air list.
    const call = el("button", "subject mono call-link", `${h.callsign}${h.gateway ? " (gateway)" : ""}`);
    call.type = "button";
    call.title = `Open a private chat with ${h.callsign}`;
    call.onclick = () => askChat(h.callsign, () => { location.href = `/app#dm=${encodeURIComponent(h.callsign)}`; });
    what.append(call, el("span", "who", [h.band || medium(h.medium), h.grid].filter(Boolean).join(" · ")));
    li.append(el("span", "when", age), what);
    if (h.snr !== null && h.snr !== undefined) {
      // 10 dB or more with the radios in one room; under 6 dB, check levels.
      li.append(el("span", `snr ${h.snr >= 10 ? "up" : h.snr >= 6 ? "amber" : "down"}`, `${h.snr.toFixed(0)} dB`));
    }
    return li;
  }, running ? "Nobody heard yet." : "Station stopped.");
  const mail = d.relay_mail || [];
  fill($("relay"), mail.slice(0, MAIL_FIRST), mailRow, running ? "No mail through this station yet." : "Station stopped.");
  const older = mail.slice(MAIL_FIRST);
  $("relay-more").hidden = !older.length;
  $("relay-more-label").textContent = `${older.length} older`;
  fill($("relay-old"), older, mailRow, "");
  $("mail-count").textContent = mail.length ? `${mail.length} recent` : "";
  const out = d.outbox || [];
  $("outbox-box").hidden = !out.length;
  fill($("outbox"), out, mailRow, "");
}

function drawDiagnostics(d) {
  $("errors-box").hidden = !d.errors.length;
  $("errors").textContent = d.errors.join("\n");
  const log = $("log");
  const atEnd = log.scrollTop + log.clientHeight >= log.scrollHeight - 4;
  log.textContent = d.log.join("\n");
  if (atEnd) log.scrollTop = log.scrollHeight;
}

function draw(d) {
  const s = d.status || {};
  const running = d.station.running;
  me = s.callsign || "";
  $("call").textContent = me;
  setFreq = d.frequency || "";
  shown = { mode: s.mode, preset: s.preset };
  drawStatus(d);
  drawPickers(d.choices || {}, running, s);
  drawDial(d.dial, s);
  drawMailGateway(d.mail_gateway, s);
  drawGatewayMode(d.gateway_mode, d.mail_gateway, s);
  drawFileSend(d.file_send, s);
  drawDuty(d.duty, s);
  drawBtFast(d.bt_vhf_fast);
  drawEnc(d.encrypt);
  drawRadio(running, s);
  drawLists(d);
  drawDiagnostics(d);
  $("updated").textContent = `Updated ${new Date().toLocaleTimeString()}`;
}

async function poll() {
  try {
    const r = await fetch("/api/gateway", { cache: "no-store" });
    if (r.status === 401) { location.href = "/login"; return; }
    draw(await r.json());
  } catch (e) {
    $("updated").textContent = `Cannot reach the station's page: ${e.message}`;
  }
}

// The frequency from wcr.toml, known while the station is stopped too.
let setFreq = "";

async function act(what) {
  const ask = what === "start"
    ? `Start the station? It will transmit on ${setFreq || "its set frequency"} (beacons and gateway replies). You are the control operator.`
    : "Stop the station? It stays off the air until Start is pressed.";
  if (!confirm(ask)) return;
  $("action").textContent = what === "start" ? "Starting…" : "Stopping…";
  $("start").disabled = $("stop").disabled = true;
  try {
    await fetch(`/api/station/${what}`, { method: "POST" });
  } finally {
    $("action").textContent = "";
    poll();
  }
}

// Mode and preset pickers (#226): the same /mode and /preset the desktop
// app's pickers send, after a confirm. The list is redrawn only when it
// changes, and never while the operator has it open.
let pickBusy = false;

function fillSelect(sel, items, current) {
  const key = JSON.stringify(items.map((i) => i.value));
  if (sel.dataset.key !== key) {
    sel.replaceChildren(...items.map((i) => {
      const o = el("option", "", i.name || i.value);
      o.value = i.value;
      if (i.about) o.title = i.about;
      return o;
    }));
    sel.dataset.key = key;
  }
  if (document.activeElement !== sel && !pickBusy) sel.value = current || "";
}

function drawPickers(c, running, s) {
  const mode = $("mode-pick"), preset = $("preset-pick");
  fillSelect(mode, c.modes || [], s.mode);
  const presets = c.presets || [];
  $("preset-label").hidden = !presets.length;
  fillSelect(preset, presets, s.preset);
  mode.disabled = preset.disabled = !running || pickBusy;
}

async function pick(what, sel, current) {
  const value = sel.value;
  if (!value || value === current) return;
  const opt = sel.selectedOptions[0];
  const ask = what === "mode"
    ? value === "radio"
      ? "Switch to Radio? Hub chat stops and messages go on RF only. You are the control operator."
      : `Switch the station to ${opt ? opt.textContent : value}?`
    : `Change the preset to ${value}?${opt && opt.title ? `\n${opt.title}` : ""}`;
  if (!confirm(ask)) { sel.value = current || ""; return; }
  pickBusy = true;
  $("action").textContent = `Setting ${what}…`;
  try {
    const r = await fetch("/api/station/setting", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ what, value }),
    });
    const d = await r.json().catch(() => ({}));
    $("action").textContent = r.ok ? "" : d.error || `could not set ${what}`;
  } finally {
    pickBusy = false;
    setTimeout(poll, 500);
  }
}

// Dial frequency (#334): the same /radio freq the desktop app sends. Saved
// in wcr.toml while stopped too. wcr never retunes the radio itself.
let dialEdited = false;

function drawDial(g, s) {
  if (!g) return;
  const spot = $("dial-spot");
  const items = [{ value: "", name: "Calling spots…" }, ...(g.spots || []).map((p) => ({ value: p.mhz, name: p.name }))];
  fillSelect(spot, items, "");
  if (!dialEdited && document.activeElement !== $("dial-mhz")) $("dial-mhz").value = g.mhz || "";
  // With CAT on the station reads the dial from the radio, and that wins.
  const live = s.frequency ? `${s.frequency}${s.band ? ` (${s.band})` : ""}` : "";
  $("dial-now").textContent = g.cat
    ? `CAT is on: the station reads the dial from the radio${live ? `, now ${live}` : ""}. A typed dial is replaced at the next reading.`
    : live ? `Station dial now: ${live}.` : g.mhz ? `Saved: ${g.mhz} MHz, used at the next Start.` : "No dial set yet.";
  if (!dialEdited) $("dial-warn").textContent = g.warning || "";
}

async function saveDial() {
  const value = $("dial-mhz").value.trim();
  if (!/^\d+(\.\d+)?\s*(mhz|khz)?$/i.test(value)) { $("dial-warn").textContent = "Type the dial in MHz, e.g. 144.950"; return; }
  if (!confirm(`Set the dial to ${value} MHz?\nwcr does not retune the radio: turn the radio's own dial to ${value} too. You are the control operator.`)) return;
  $("dial-save").disabled = true;
  try {
    const r = await fetch("/api/station/setting", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ what: "freq", value }),
    });
    const d = await r.json().catch(() => ({}));
    if (r.ok) {
      dialEdited = false;
      $("dial-mhz").value = "";
      $("dial-warn").textContent = d.warning || "";
      $("action").textContent = `Dial set to ${d.now}.`;
    } else {
      $("dial-warn").textContent = d.error || "could not set the dial";
    }
  } finally {
    $("dial-save").disabled = false;
    setTimeout(poll, 500);
  }
}

$("dial-mhz").addEventListener("input", () => { dialEdited = true; $("dial-warn").textContent = ""; });
$("dial-mhz").addEventListener("keydown", (e) => { if (e.key === "Enter") saveDial(); });
$("dial-spot").addEventListener("change", () => {
  if (!$("dial-spot").value) return;
  $("dial-mhz").value = $("dial-spot").value;
  $("dial-spot").value = "";
  dialEdited = true;
  $("dial-warn").textContent = "";
});
$("dial-save").addEventListener("click", saveDial);

// Setup's mail gateway (#274): only in Radio+, Auto or a callsign. The
// typed callsign is kept when Auto is picked.
let mailgwEdited = false;

function drawMailGateway(g, s) {
  const box = $("mailgw-box");
  const mode = s.mode || (g && g.mode) || "";
  box.hidden = !g || mode !== "radio-plus";
  if (box.hidden) return;
  if (!mailgwEdited) {
    $("mailgw-auto").checked = !!g.auto;
    $("mailgw-pin").checked = !g.auto;
    if (document.activeElement !== $("mailgw-call")) $("mailgw-call").value = g.gateway || "";
  }
  const auto = $("mailgw-auto").checked;
  $("mailgw-call").disabled = auto;
  $("mailgw-how").textContent = auto
    ? "Auto asks which gateways hear you and uses the best two-way link."
    : "Mail and Check mail always go to this station.";
  $("mailgw-now").textContent = s.mail_gateway ? `Now: ${s.mail_gateway}` : "";
}

// Saved as soon as a choice is made (Auto, or a callsign once typing ends),
// so leaving the page does not lose it (#284). Save stays for the habit.
for (const id of ["mailgw-auto", "mailgw-pin"]) {
  $(id).addEventListener("change", () => {
    mailgwEdited = true;
    $("mailgw-call").disabled = $("mailgw-auto").checked;
    if ($("mailgw-auto").checked || $("mailgw-call").value.trim()) saveMailGateway();
  });
}
$("mailgw-call").addEventListener("input", () => { mailgwEdited = true; });
$("mailgw-call").addEventListener("change", () => { if (mailgwEdited) saveMailGateway(); });
$("mailgw-save").addEventListener("click", saveMailGateway);
async function saveMailGateway() {
  const value = $("mailgw-auto").checked ? "auto" : $("mailgw-call").value.trim().toUpperCase();
  if (!value) { $("action").textContent = "Type the gateway's callsign, or pick Auto."; return; }
  $("action").textContent = "Saving the mail gateway…";
  try {
    const r = await fetch("/api/station/setting", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ what: "mail_gateway", value }),
    });
    const d = await r.json().catch(() => ({}));
    $("action").textContent = r.ok ? "Mail gateway saved." : d.error || "could not save the mail gateway";
    if (r.ok) mailgwEdited = false;
  } finally {
    setTimeout(poll, 500);
  }
}

// Gateway mode (#272): chat and mail (the default) or mail only. Shown in
// internet-radio only; saved in wcr.toml, so it works while stopped too.
let gwmodeEdited = false;

function drawGatewayMode(saved, g, s) {
  const box = $("gwmode-box");
  const mode = s.mode || (g && g.mode) || "";
  box.hidden = !saved || mode !== "internet-radio";
  if (box.hidden) return;
  // The running station's word wins; the saved one shows while stopped.
  const now = s.gateway_mode || saved;
  if (!gwmodeEdited) {
    $("gwmode-mail").checked = now === "mail-only";
    $("gwmode-chat").checked = now !== "mail-only";
  }
  $("gwmode-how").textContent = $("gwmode-mail").checked
    ? "Mail only: this station hears and shows chat but does not relay it, answer it or carry hub chat onto the air. Mail, and lines you type here, still go out."
    : "Chat and mail: this station relays chat lines and receipts over the air, and carries hub chat to stations it has heard.";
}

for (const id of ["gwmode-chat", "gwmode-mail"]) {
  $(id).addEventListener("change", () => {
    gwmodeEdited = true;
    drawGatewayMode("chat-and-mail", null, { mode: "internet-radio" });
  });
}
$("gwmode-save").addEventListener("click", async () => {
  const value = $("gwmode-mail").checked ? "mail-only" : "chat-and-mail";
  $("action").textContent = "Saving the gateway mode…";
  try {
    const r = await fetch("/api/station/setting", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ what: "gateway_mode", value }),
    });
    const d = await r.json().catch(() => ({}));
    $("action").textContent = r.ok
      ? `Gateway mode saved: ${value === "mail-only" ? "mail only" : "chat and mail"}.`
      : d.error || "could not save the gateway mode";
    if (r.ok) gwmodeEdited = false;
  } finally {
    setTimeout(poll, 500);
  }
});

// File send (#365): burst or pieces for a file in a direct chat. Shown on
// the presets that carry files; saved in wcr.toml, so it works while stopped.
let filesendEdited = false;
const FILE_PRESETS = ["vhf-fm", "vhf-fast", "afsk-1200"];

function drawFileSend(saved, s) {
  const box = $("filesend-box");
  const preset = s.preset || "";
  // While stopped the preset is not known here: show it anyway.
  box.hidden = !saved || (preset !== "" && !FILE_PRESETS.includes(preset));
  if (box.hidden) return;
  if (!filesendEdited) $("filesend-pick").value = s.file_send || saved;
  const v = $("filesend-pick").value;
  const burst = v === "burst" || (v === "auto" && preset === "vhf-fast");
  const how = burst
    ? "Burst: every piece back to back, then the far end says once what it lacks and only that goes again. For a strong link."
    : "Pieces: one piece at a time, each with its own receipt. Slower; for a weak or marginal link.";
  $("filesend-how").textContent = v === "auto" ? `Auto, now ${how}` : how;
}

$("filesend-pick").addEventListener("change", () => {
  filesendEdited = true;
  drawFileSend($("filesend-pick").value, { preset: shown.preset });
});
$("filesend-save").addEventListener("click", async () => {
  const value = $("filesend-pick").value;
  $("action").textContent = "Saving file send…";
  try {
    const r = await fetch("/api/station/setting", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ what: "file_send", value }),
    });
    const d = await r.json().catch(() => ({}));
    $("action").textContent = r.ok ? `File send saved: ${value}.` : d.error || "could not save file send";
    if (r.ok) filesendEdited = false;
  } finally {
    setTimeout(poll, 500);
  }
});

// Radio type (#365): rests between long blocks of TX so an uncooled
// handheld does not heat-fade. Saved in wcr.toml as [rf] duty.
let dutyEdited = false;
const DUTY_HOW = {
  handheld: "Handheld: the radio rests 20 s after each 2 min block of mail TX, so it does not overheat.",
  mobile: "Mobile: the radio rests 10 s after each 2 min block of mail TX.",
  base: "Base: no rests, for a cooled rig.",
};

function drawDuty(saved, s) {
  const box = $("duty-box");
  box.hidden = !saved;
  if (box.hidden) return;
  if (!dutyEdited) $("duty-pick").value = s.duty || saved;
  $("duty-how").textContent = DUTY_HOW[$("duty-pick").value] || "";
}

$("duty-pick").addEventListener("change", () => {
  dutyEdited = true;
  $("duty-how").textContent = DUTY_HOW[$("duty-pick").value] || "";
});
$("duty-save").addEventListener("click", async () => {
  const value = $("duty-pick").value;
  $("action").textContent = "Saving radio type…";
  try {
    const r = await fetch("/api/station/setting", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ what: "duty", value }),
    });
    const d = await r.json().catch(() => ({}));
    $("action").textContent = r.ok ? `Radio type saved: ${value}.` : d.error || "could not save radio type";
    if (r.ok) dutyEdited = false;
  } finally {
    setTimeout(poll, 500);
  }
});

// Experimental vhf-fast over Bluetooth (#392). Shown only on a Bluetooth
// audio radio. Saved in wcr.toml as [modem] experimental_bt_vhf_fast.
let btFastEdited = false;

function drawBtFast(g) {
  const box = $("btfast-box");
  box.hidden = !g;
  if (box.hidden) return;
  if (!btFastEdited) $("btfast-on").checked = !!g.on;
  $("btfast-warn").textContent = $("btfast-on").checked ? g.warning || "" : "";
}

$("btfast-on").addEventListener("change", () => { btFastEdited = true; });
$("btfast-save").addEventListener("click", async () => {
  const value = $("btfast-on").checked ? "on" : "off";
  $("action").textContent = "Saving experimental setting…";
  try {
    const r = await fetch("/api/station/setting", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ what: "bt_vhf_fast", value }),
    });
    const d = await r.json().catch(() => ({}));
    $("action").textContent = r.ok
      ? (value === "on" ? "Now on vhf-fast over Bluetooth (experimental)." : "vhf-fast over Bluetooth off.")
      : d.error || "could not save the experimental setting";
    if (r.ok) btFastEdited = false;
  } finally {
    setTimeout(poll, 500);
  }
});

// Encryption by default (2026-12). Saved in wcr.toml as [encryption].
// Switching it on shows the licence warning first, until accepted once.
let encEdited = false;
let encState = null;

function drawEnc(g) {
  encState = g || null;
  const box = $("enc-box");
  box.hidden = !g;
  if (box.hidden) return;
  if (!encEdited) $("enc-on").checked = !!g.on;
}

function encWarning(onYes) {
  const d = document.createElement("dialog");
  d.className = "ask";
  d.setAttribute("aria-label", "Encryption and your licence");
  const h = document.createElement("h2");
  h.textContent = "Encryption and your licence";
  const p = document.createElement("p");
  p.textContent = encState.warning;
  const row = document.createElement("div");
  row.className = "row";
  const yes = document.createElement("button");
  yes.className = "primary";
  yes.type = "button";
  yes.textContent = "I understand, switch on";
  const no = document.createElement("button");
  no.className = "quiet";
  no.type = "button";
  no.textContent = "Cancel";
  yes.onclick = () => { d.close(); onYes(); };
  no.onclick = () => d.close();
  d.addEventListener("close", () => d.remove());
  row.append(yes, no);
  d.append(h, p, row);
  document.body.append(d);
  d.showModal();
}

$("enc-on").addEventListener("change", () => { encEdited = true; });
$("enc-save").addEventListener("click", () => {
  const value = $("enc-on").checked ? "on" : "off";
  const save = async () => {
    $("action").textContent = "Saving encryption setting…";
    try {
      const r = await fetch("/api/station/setting", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ what: "encrypt_default", value }),
      });
      const d = await r.json().catch(() => ({}));
      $("action").textContent = r.ok
        ? `Encryption by default ${value}.`
        : d.error || "could not save the encryption setting";
      if (r.ok) encEdited = false;
    } finally {
      setTimeout(poll, 500);
    }
  };
  if (value === "on" && encState && !encState.accepted) encWarning(save);
  else save();
});

let shown = {};
$("mode-pick").addEventListener("change", (e) => pick("mode", e.target, shown.mode));
$("preset-pick").addEventListener("change", (e) => pick("preset", e.target, shown.preset));

// ---------- 4. Diagnostics: health (#231) ----------

// /api/health every HEALTH_MS while the page is visible. Each reading is
// optional; what the system lacks is left out.
const HEALTH_MS = 5000;
let healthBusy = false;

function bytes(n) {
  if (n === null || n === undefined) return "—";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${n >= 10 || i === 0 ? Math.round(n) : n.toFixed(1)} ${u[i]}`;
}

function chip(text, state, title) {
  // state: "ok" green, "warn" amber, "bad" red, else grey.
  const cls = { ok: "up", warn: "amber", bad: "down" }[state] || "idle";
  const e = el("span", `light ${cls}`, text);
  if (title) e.title = title;
  return e;
}

function drawHealth(h) {
  const strip = [], facts = [];
  const cpu = h.cpu || {};
  if (cpu.pct !== null && cpu.pct !== undefined) {
    strip.push(chip(`CPU ${Math.round(cpu.pct)}%`, cpu.pct >= 90 ? "warn" : "ok"));
    const cores = (cpu.per_core || []).map((p) => (p === null ? "—" : `${Math.round(p)}%`)).join(" ");
    facts.push(["CPU", `${Math.round(cpu.pct)}%${cores ? ` (cores ${cores})` : ""}${cpu.mhz ? ` · ${cpu.mhz} MHz` : ""}`]);
  }
  if (cpu.load) {
    const busy = cpu.cores && cpu.load[0] > cpu.cores;
    facts.push(["load", `${cpu.load.map((l) => l.toFixed(2)).join(" ")}${busy ? " (busy)" : ""}`]);
  }
  const m = h.memory;
  if (m && m.total) {
    const used = m.total - (m.available || 0);
    const pct = Math.round((used * 100) / m.total);
    const low = m.available !== null && m.available * 10 < m.total;
    strip.push(chip(`RAM ${pct}%`, low ? "warn" : "ok", `${bytes(m.available)} available`));
    facts.push(["memory", `${bytes(used)} used of ${bytes(m.total)}, ${bytes(m.available)} available${low ? " (low)" : ""}`]);
    if (m.swap_total) facts.push(["swap", `${bytes(m.swap_used)} used of ${bytes(m.swap_total)}`]);
    const rss = Object.entries(m.rss || {}).filter(([, v]) => v).map(([k, v]) => `${k} ${bytes(v)}`);
    if (rss.length) facts.push(["station memory", rss.join(" · ")]);
  }
  if (h.temperature !== null && h.temperature !== undefined) {
    const t = h.temperature;
    const word = h.temperature_word || "ok";
    strip.push(chip(`${t.toFixed(0)} °C`, word === "hot" ? "bad" : word === "warm" ? "warn" : "ok", word));
    facts.push(["temperature", `${t.toFixed(1)} °C (${word}; a Pi slows down at 80 °C)`]);
  }
  const p = h.power;
  if (p) {
    const state = p.now.length ? "bad" : p.since_boot.length ? "warn" : "ok";
    const text = p.now.length ? p.now.join(", ") : p.since_boot.length ? "power was low" : "power ok";
    strip.push(chip(text, state, `vcgencmd get_throttled = ${p.bits}`));
    facts.push(["power", `${p.now.length ? `now: ${p.now.join(", ")}` : "OK now"}${p.since_boot.length ? `; since boot: ${p.since_boot.join(", ")}` : ""} (${p.bits})`]);
  }
  for (const d of h.disks || []) {
    const usedPct = d.pct_used;
    strip.push(chip(`disk ${usedPct}%${d.label === "/" ? "" : ` (${d.label})`}`, d.word === "very low" ? "bad" : d.word === "low" ? "warn" : "ok", `${bytes(d.free)} free`));
    facts.push([`disk ${d.label}`, `${bytes(d.free)} free of ${bytes(d.size)} (${usedPct}% used${d.word === "ok" ? "" : `, ${d.word}`})${d.label === "/" ? "" : ` · ${d.path}`}`]);
  }
  const net = h.network || {};
  for (const w of net.wifi || []) {
    strip.push(chip(`Wi-Fi ${Math.round(w.dbm)} dBm`, w.word === "weak" ? "warn" : "ok", `${w.word}, quality ${w.quality_pct}%`));
    facts.push([`Wi-Fi ${w.name}`, `${Math.round(w.dbm)} dBm, quality ${w.quality_pct}% (${w.word})`]);
  }
  const ifs = (net.interfaces || []).map((i) => `${i.name} ${i.ip}${i.serving ? " (this page)" : ""}`);
  if (ifs.length) facts.push(["network", ifs.join(" · ")]);
  if (h.clock_synced === true || h.clock_synced === false) {
    if (!h.clock_synced) strip.push(chip("clock not synced", "warn"));
    facts.push(["clock", h.clock_synced ? "synced (NTP)" : "not synced: check the internet or NTP"]);
  }
  if (h.uptime_secs) facts.push(["machine up", ago(h.uptime_secs)]);
  const sys = h.system || {};
  const about = [sys.model, sys.os, sys.kernel && `kernel ${sys.kernel}`].filter(Boolean);
  if (about.length) facts.push(["system", about.join(" · ")]);
  $("health-sys").textContent = sys.model || "";
  $("health-strip").replaceChildren(...strip);
  const dl = $("health-facts");
  dl.replaceChildren();
  for (const [k, v] of facts) dl.append(el("dt", "", k), el("dd", "", v));
  $("health-more").hidden = !facts.length;
}

async function healthTick() {
  if (healthBusy || document.hidden) return;
  healthBusy = true;
  try {
    const r = await fetch("/api/health", { cache: "no-store" });
    if (r.status === 401) { location.href = "/login"; return; }
    drawHealth(await r.json());
  } catch (e) {
    // The main poll reports a lost connection.
  } finally {
    healthBusy = false;
  }
}

// Open or closed sections are remembered on this browser.
for (const id of ["log-box", "health-more", "settings-box", "level-help", "wf-key-box", "relay-more"]) {
  try {
    if (localStorage.getItem(`wcr.${id}`) === "open") $(id).open = true;
  } catch (e) { /* private window: closed */ }
  $(id).addEventListener("toggle", () => {
    try { localStorage.setItem(`wcr.${id}`, $(id).open ? "open" : "closed"); } catch (e) { /* ignore */ }
  });
}


// Software card (#280): see and install updates, restart on the installed
// version. Release candidates are command-line only (wcr update --rc). While an update restarts the page's own
// process, the page waits for it to answer again and reloads.
const SW_MS = 15000;
let sw = null;
let swWaiting = false;

function swDraw(d) {
  sw = d;
  $("sw-version").textContent = `Running ${d.running}`;
  const line = $("sw-line");
  const phase = d.phase || "";
  let text = "Up to date.";
  let cls = "up";
  if (d.restart_needed) {
    text = `Installed ${d.installed} / Running ${d.running}. Restart to finish the update.`;
    cls = "amber";
  } else if (d.available) {
    text = `Update available (${d.available}).`;
    cls = "amber";
  } else if (d.building) {
    text = `${d.building} is still being built. It will be offered when it is ready.`;
    cls = "";
  } else if (d.check_error) {
    // The raw error (a long URL) stays in the tooltip, not on the card.
    text = /^network:/.test(d.check_error)
      ? "Could not reach GitHub to check for updates. Is this station online?"
      : `Could not check for updates: ${d.check_error}`;
    cls = "down";
  } else if (d.checked === null || d.checked === undefined) {
    text = "Checking for updates…";
    cls = "";
  }
  line.textContent = text;
  line.title = d.check_error && !d.available && !d.restart_needed ? d.check_error : "";
  line.className = `lead ${cls}`;
  $("sw-phase").hidden = !phase;
  $("sw-phase").textContent = phase;
  $("sw-error").textContent = d.error || "";
  const busy = !!phase;
  $("sw-update").hidden = !d.available || d.restart_needed;
  $("sw-update").textContent = d.available ? `Update to ${d.available}` : "Update";
  $("sw-restart").hidden = !d.restart_needed;
  for (const id of ["sw-update", "sw-restart", "sw-check"]) $(id).disabled = busy;
  $("sw-note").textContent = d.note || "";
  $("sw-note").className = /^Rolled back|^Could not roll back/.test(d.note || "") ? "note" : "meta";
  if (phase === "Restarting") swAwaitRestart(d.running);
}

async function swFetch(path, body) {
  const r = await fetch(path, body === undefined
    ? { cache: "no-store" }
    : { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
  if (r.status === 401) { location.href = "/login"; return null; }
  const d = await r.json().catch(() => ({}));
  if (!r.ok) { $("sw-error").textContent = d.error || `HTTP ${r.status}`; return null; }
  return d;
}

let swTimer = null;
async function swTick() {
  if (swWaiting) return;
  try {
    const d = await swFetch("/api/update");
    // A restart came and went between two polls: load the new page.
    if (d && sw && d.running !== sw.running) { location.reload(); return; }
    if (d) swDraw(d);
  } catch (e) { /* the main poll reports a lost connection */ }
  clearTimeout(swTimer);
  swTimer = setTimeout(swTick, sw && sw.phase ? 1000 : SW_MS);
}

// The page's process is being replaced: wait for it to answer with a new
// start, then reload so the page itself is the new version's.
async function swAwaitRestart(was) {
  if (swWaiting) return;
  swWaiting = true;
  $("sw-phase").hidden = false;
  $("sw-phase").textContent = "Restarting: the page reloads by itself when the station is back.";
  const began = Date.now();
  let gone = false;
  while (Date.now() - began < 20 * 60 * 1000) {
    await new Promise((res) => setTimeout(res, 2000));
    try {
      const r = await fetch("/api/update", { cache: "no-store" });
      if (r.status === 401) { location.href = "/login"; return; }
      const d = await r.json();
      if (gone || d.running !== was || !d.phase) { location.reload(); return; }
    } catch (e) {
      gone = true;
    }
  }
  swWaiting = false;
  swTick();
}

async function swApply() {
  if (!sw || !sw.available) return;
  const ask = `Update to ${sw.available}? The station restarts once the radio is quiet (nothing is cut off) and comes back as it is now (${$("start").hidden ? "running" : "stopped"}). If the new version does not start, this one comes back by itself.`;
  if (!confirm(ask)) return;
  const d = await swFetch("/api/update/apply", {});
  if (d) swTick();
}

$("sw-update").addEventListener("click", swApply);
$("sw-restart").addEventListener("click", async () => {
  if (!confirm("Restart on the installed version? It waits for the radio to be quiet, then the station comes back as it is now.")) return;
  if (await swFetch("/api/update/restart", {})) swTick();
});
$("sw-check").addEventListener("click", async () => {
  $("sw-line").textContent = "Checking for updates…";
  const d = await swFetch("/api/update/check", {});
  if (d) swDraw(d);
});
swTick();

$("start").addEventListener("click", () => act("start"));
$("stop").addEventListener("click", () => act("stop"));
poll();
setInterval(poll, POLL_MS);
setInterval(wfTick, WF_MS);
trafficTick();
setInterval(trafficTick, POLL_MS);
healthTick();
setInterval(healthTick, HEALTH_MS);
document.addEventListener("visibilitychange", () => { if (!document.hidden) { healthTick(); trafficTick(); } });
