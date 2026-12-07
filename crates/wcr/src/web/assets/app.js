// SPDX-License-Identifier: Apache-2.0
// App view: Live Chat over one Server-Sent Events stream (/api/events),
// mail and stations polled only while their tab is showing.
"use strict";

const POLL_MS = 5000;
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

function clock(ts) {
  if (!ts) return "";
  const d = new Date(ts * 1000);
  const time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
  if (d.toDateString() === new Date().toDateString()) return time;
  return `${d.toLocaleDateString([], { day: "numeric", month: "short" })} ${time}`;
}

function ago(secs) {
  if (secs < 60) return `${secs}s`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m`;
  if (secs < 86400) return `${Math.floor(secs / 3600)}h`;
  return `${Math.floor(secs / 86400)}d`;
}

async function post(path, body) {
  const r = await fetch(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body || {}),
  });
  if (r.status === 401) location.href = "/login";
  let data = {};
  try { data = await r.json(); } catch (_) { /* empty answer */ }
  if (!r.ok) throw new Error(data.error || `${r.status} ${r.statusText}`);
  return data;
}

async function getJson(path) {
  const r = await fetch(path);
  if (r.status === 401) location.href = "/login";
  if (!r.ok) {
    let why = `${r.status}`;
    try { why = (await r.json()).error || why; } catch (_) { /* not JSON */ }
    throw new Error(why);
  }
  return r.json();
}

// ---------- tabs ----------
let tab = "chat";
const TABS = ["chat", "mail", "stations", "traffic"];
const PANEL = { traffic: "traffic-tab" };
function showTab(name) {
  tab = name;
  for (const t of TABS) {
    $(PANEL[t] || t).hidden = t !== name;
    $(`tab-${t}`).setAttribute("aria-selected", String(t === name));
  }
  try { localStorage.setItem("wcr-tab", name); } catch (_) { /* private mode */ }
  if (name === "mail") loadMail();
  if (name === "stations") loadStations();
  if (name === "traffic") trafficTick();
}
for (const t of TABS) $(`tab-${t}`).onclick = () => showTab(t);

// ---------- chat ----------
const chat = { me: "", up: false, convs: new Map(), order: [], active: "#bulletin", unread: new Map() };

function conv(id) {
  if (!chat.convs.has(id)) chat.convs.set(id, new Map());
  if (!chat.order.includes(id)) chat.order.unshift(id);
  return chat.convs.get(id);
}

function touch(id) {
  chat.order = [id, ...chat.order.filter((c) => c !== id)];
}

function setLink(up) {
  chat.up = up;
  const l = $("link");
  l.className = `light ${up ? "up" : "down"}`;
  l.textContent = up ? "station up" : "station down";
  l.title = l.textContent;
  $("send").disabled = !up;
}

function onEvent(ev) {
  if (ev.type === "hello") {
    chat.me = ev.me || "";
    $("call").textContent = chat.me;
    chat.convs.clear();
    chat.order = [];
    for (const c of ev.convs) {
      const m = conv(c.id);
      for (const l of c.lines) m.set(l.seq, l);
    }
    chat.order = ev.convs.map((c) => c.id);
    conv(chat.active);
    setLink(ev.up);
    drawConvs();
    drawLines(true);
  } else if (ev.type === "link") {
    setLink(ev.up);
    if (ev.me) { chat.me = ev.me; $("call").textContent = ev.me; }
  } else if (ev.type === "reset") {
    conv(ev.conv).clear();
    if (ev.conv === chat.active) drawLines(true);
  } else if (ev.type === "line") {
    const l = ev.line;
    const m = conv(l.conv);
    const fresh = !m.has(l.seq);
    m.set(l.seq, l);
    if (fresh) {
      touch(l.conv);
      if (l.conv !== chat.active || document.hidden) {
        if (!l.mine && !l.sys) chat.unread.set(l.conv, (chat.unread.get(l.conv) || 0) + 1);
      }
      drawConvs();
    }
    if (l.conv === chat.active) drawLine(l);
    clearFileNote(l);
  } else if (ev.type === "gone") {
    forget(ev.conv);
  } else if (ev.type === "notice") {
    $("chat-note").textContent = ev.text;
    // A key swap or padlock change: the padlock may read differently now.
    if (/\u{1f512}|\u{1f513}|\u{1f511}|ncryption/u.test(ev.text || "")) loadEnc();
  }
}

// ---------- encryption (2026-12) ----------
// The padlock in a direct chat and in New mail. The station holds the state
// (/api/stations "encrypt"); the licence warning is accepted once.
let enc = { accepted: false, def: false, chats: {}, swaps: {}, me: "", known: false };

async function loadEnc() {
  try {
    const st = await getJson("/api/stations");
    const e = st.encrypt || {};
    enc = { accepted: !!e.accepted, def: !!e.default, chats: e.chats || {}, swaps: e.swaps || {}, me: st.me || "", known: e.accepted !== null && e.accepted !== undefined };
  } catch (_) { /* keep the last */ }
  drawLock();
  drawMailLock();
  drawLockBar();
  // A key swap under way: follow it every second until it settles.
  clearTimeout(lockFollow);
  if (Object.keys(enc.swaps).length) lockFollow = setTimeout(loadEnc, 1000);
}

// ---------- lock bar (2026-12-07) ----------
// While keys swap with a station, its chat is locked: the bar stands in for
// the message box, then the chat unlocks once the swap is proven.
let lockFollow = 0;
let lockTick = 0;

function swapOf(id) {
  return isGroup(id) ? null : enc.swaps[id.toUpperCase()] || null;
}

function clock(s) {
  s = Math.max(0, s);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function lockWords(v, peer, now) {
  const left = (v.next_at || 0) - now;
  switch (v.state) {
    case "asking":
      return [`Asking ${peer} for its key`, `Waiting for a clear channel · try ${v.tries} of ${v.of}`];
    case "waiting":
      return [`Waiting for ${peer} to answer`, v.tries >= v.of
        ? `Last try · giving up in ${clock(left)}`
        : `Next try in ${clock(left)} · try ${v.tries} of ${v.of}`];
    case "proven":
      return [`Keys swapped with ${peer}`, "Encryption proven. The chat unlocks now."];
    default:
      return [`No answer from ${peer}`, `Tried ${Math.max(1, v.tries)} times. They may be out of range, or not updated yet.`];
  }
}

// The modem73 look draws the track as text: [key] M7TJF [··>>>···] G4QAX.
function lockAscii(v, peer) {
  const t = Date.now() / 1000;
  let cells;
  if (v.state === "proven") cells = "===##===";
  else if (v.state === "failed") cells = "===x····";
  else if (v.state === "waiting") cells = "=======" + ((t * 2) % 1 < 0.5 ? "?" : " ");
  else {
    const at = Math.floor(t * 6) % 8;
    cells = Array.from({ length: 8 }, (_, i) => ((i + 8 - at) % 8 < 3 ? ">" : "·")).join("");
  }
  return `[key] ${enc.me} [${cells}] ${peer}`;
}

function drawLockBar() {
  const bar = $("lockbar");
  const id = chat.active;
  const v = swapOf(id);
  bar.hidden = !v;
  $("compose").hidden = !!v;
  const sealed = !isGroup(id) && sealedFor(id);
  $("text").placeholder = sealed ? `Encrypted message to ${id}` : "Message";
  clearInterval(lockTick);
  if (!v) return;
  const peer = id.toUpperCase();
  bar.className = `lockbar ${v.state}`;
  bar.querySelector(".ours").textContent = enc.me.slice(0, 2);
  bar.querySelector(".theirs").textContent = peer.slice(0, 2);
  const draw = () => {
    const now = Math.floor(Date.now() / 1000);
    const [title, sub] = lockWords(v, peer, now);
    bar.querySelector(".lb-title").textContent = title;
    bar.querySelector(".lb-sub").textContent = sub;
    bar.querySelector(".lb-ascii").textContent = lockAscii(v, peer);
    let f = 1;
    if (v.state === "waiting" && v.next_at > v.since) f = Math.min(1, Math.max(0, (now - v.since) / (v.next_at - v.since)));
    bar.querySelector(".lb-fill").style.width = `${(f * 100).toFixed(1)}%`;
  };
  draw();
  lockTick = setInterval(draw, 150);
  const busy = v.state === "asking" || v.state === "waiting";
  $("lb-cancel").hidden = !busy;
  $("lb-off").hidden = v.state !== "failed";
  $("lb-retry").hidden = v.state !== "failed";
}

async function lockSay(word) {
  const id = chat.active;
  try {
    await post("/api/station/setting", { what: "encrypt", value: `${id} ${word}` });
    if (word === "off") enc.chats[id.toUpperCase()] = false;
    setTimeout(loadEnc, 300);
  } catch (err) {
    $("chat-note").textContent = err.message;
  }
}
$("lb-cancel").onclick = () => lockSay("off");
$("lb-off").onclick = () => lockSay("off");
$("lb-retry").onclick = () => lockSay("retry");

function sealedFor(call) {
  const c = enc.chats[call.toUpperCase()];
  return enc.accepted && (c === undefined ? enc.def : !!c);
}

const ENC_WARNING = "Encryption may be illegal on your band. Amateur licences in the UK, the US and most countries forbid messages that hide their meaning. Only switch this on where your licence and band rules allow it. You are responsible for how you use it.";

// The licence warning; on yes the station records it, then `onYes` runs.
function askEncrypt(onYes) {
  const d = el("dialog", "ask");
  d.setAttribute("aria-label", "Encryption and your licence");
  d.append(el("h2", "", "Encryption and your licence"), el("p", "", ENC_WARNING));
  const row = el("div", "row");
  const yes = el("button", "primary", "I understand, switch on");
  yes.type = "button";
  const no = el("button", "quiet", "Cancel");
  no.type = "button";
  yes.onclick = async () => {
    d.close();
    try {
      await post("/api/station/setting", { what: "encrypt", value: "accept" });
      enc.accepted = true;
      onYes();
    } catch (err) {
      $("chat-note").textContent = err.message;
    }
  };
  no.onclick = () => d.close();
  d.addEventListener("close", () => d.remove());
  row.append(yes, no);
  d.append(row);
  document.body.append(d);
  d.showModal();
  no.focus();
}

function drawLock() {
  const b = $("conv-lock");
  const id = chat.active;
  b.hidden = isGroup(id) || !enc.known;
  if (b.hidden) return;
  const on = sealedFor(id);
  const v = swapOf(id);
  const busy = !!v && (v.state === "asking" || v.state === "waiting");
  b.classList.toggle("busy", busy);
  b.classList.toggle("failed", !!v && v.state === "failed");
  if (v && v.state === "failed") {
    b.replaceChildren(document.createTextNode("\u{1f512}"), el("span", "label", " No answer"));
    b.setAttribute("aria-label", "No answer to the key swap");
    b.title = "This station did not answer the key swap. Click to turn the padlock off.";
    return;
  }
  if (busy) {
    b.replaceChildren(el("span", "spin"), el("span", "label", " Encrypting…"));
    b.setAttribute("aria-label", "Encrypting");
    b.title = "Swapping keys with this station. Click to stop and send unencrypted instead.";
    return;
  }
  b.replaceChildren(document.createTextNode(on ? "\u{1f512}" : "\u{1f513}"), el("span", "label", on ? " Encrypted" : " Unencrypted"));
  b.setAttribute("aria-label", on ? "Encrypted" : "Unencrypted");
  b.classList.toggle("on", on);
  b.title = on
    ? "Messages and files to this station are encrypted. Click to send them unencrypted instead."
    : "Click to encrypt messages and files to this station. Keys swap over the air by themselves on the first message.";
}

$("conv-lock").onclick = () => {
  const id = chat.active;
  const on = !sealedFor(id);
  const go = async () => {
    try {
      await post("/api/station/setting", { what: "encrypt", value: `${id} ${on ? "on" : "off"}` });
      enc.chats[id.toUpperCase()] = on;
      drawLock();
      setTimeout(loadEnc, 300);
    } catch (err) {
      $("chat-note").textContent = err.message;
    }
  };
  if (on && !enc.accepted) askEncrypt(go);
  else go();
};

// New mail: null follows the station's default until the padlock is clicked.
// Only Radio+ mail goes over the air, so only Radio+ shows it.
let mailSealed = null;
function mailSealedNow() {
  return enc.accepted && (mailSealed === null ? enc.def : mailSealed);
}
function drawMailLock() {
  const row = $("m-lock-row");
  row.hidden = mailMode !== "radio-plus" || !enc.known;
  $("m-lock-words").hidden = row.hidden;
  if (row.hidden) return;
  const on = mailSealedNow();
  $("m-lock").textContent = on ? "\u{1f512} Encrypted" : "\u{1f513} Unencrypted";
  $("m-lock").classList.toggle("on", on);
  $("m-lock-words").textContent = on
    ? "Encrypted over the radio. Your mail gateway opens it to send it on, like any mail server."
    : "Goes unencrypted over the radio.";
}
$("m-lock").onclick = () => {
  const on = !mailSealedNow();
  const go = () => { mailSealed = on; drawMailLock(); };
  if (on && !enc.accepted) askEncrypt(go);
  else go();
};

// The "sending NAME to CALL: … [ok] on the file line means …" note goes
// once that file line shows [ok] or [no] (QA #365 rc11).
function clearFileNote(l) {
  if (!l.mine || !l.ticks || !/\[(ok|all|no)/.test(l.ticks)) return;
  if (!(l.text || "").startsWith("📎 ")) return;
  const cut = l.text.lastIndexOf(" (");
  if (cut < 3) return;
  const name = l.text.slice(3, cut);
  const note = $("chat-note");
  const t = note.textContent || "";
  if (t.startsWith(`sending ${name} to `) && t.includes("on the file line means")) note.textContent = "";
}

function drawConvs() {
  let total = 0;
  for (const n of chat.unread.values()) total += n;
  document.title = total ? `(${total}) WeeChat Radio` : "WeeChat Radio";
  const ul = $("convs");
  ul.replaceChildren();
  for (const id of chat.order) {
    const li = el("li", id === chat.active ? "active" : "");
    const b = el("button", "conv-btn", id);
    b.type = "button";
    b.onclick = () => openConv(id);
    const n = chat.unread.get(id) || 0;
    if (n) b.append(el("span", "badge", String(n)));
    li.append(b);
    ul.append(li);
  }
}

// `when` is the station's local "YYYY-MM-DD HH:MM:SS": the time today,
// the date and time on older lines.
function lineWhen(when) {
  if (!when) return "";
  const [day, time] = when.split(" ");
  const t = (time || "").slice(0, 5);
  const d = new Date(`${day}T00:00:00`);
  const today = new Date();
  if (isNaN(d) || d.toDateString() === today.toDateString()) return t;
  return `${d.toLocaleDateString([], { day: "numeric", month: "short" })} ${t}`;
}

// "📎 name (size) saved to PATH": the name downloads the file from the
// station, and only the folder follows "saved to" (home shown as ~), so a
// phone does not wrap a long path mid-word.
function textNode(text) {
  const span = el("span", "text", text);
  const cut = text.startsWith("📎 ") ? text.lastIndexOf(" saved to ") : -1;
  if (cut < 0) return span;
  const path = text.slice(cut + " saved to ".length).trim();
  if (!path) return span;
  const a = document.createElement("a");
  a.href = `/api/chat/received?path=${encodeURIComponent(path)}`;
  a.title = `Download this file from the station: ${path}`;
  a.setAttribute("download", "");
  const nameEnd = text.lastIndexOf(" (", cut);
  const slash = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  if (nameEnd <= 3 || slash < 0) {
    a.textContent = path;
    span.replaceChildren(text.slice(0, cut + " saved to ".length), a);
    return span;
  }
  a.className = "file";
  a.textContent = text.slice(3, nameEnd);
  const folder = el("span", "path");
  const home = path.slice(0, slash).replace(/^(\/home\/[^/]+|\/Users\/[^/]+|\/root|[A-Za-z]:\\Users\\[^\\]+)(?=[/\\]|$)/, "~");
  // A soft break after each slash lets the folder wrap there.
  for (const part of home.split(/(?<=[/\\])/)) folder.append(part, document.createElement("wbr"));
  span.replaceChildren("📎 ", a, text.slice(nameEnd, cut + " saved to ".length), folder);
  return span;
}

// Our own long message (#403): one block per piece, in order. Yellow on
// the air, green when that piece's own receipt is back, red when it failed
// after every retry, hollow while it waits for the air.
const BLOCK = { q: ["queued", "□", "not on the air yet"], s: ["sending", "■", "on the air, waiting for its receipt"], a: ["confirmed", "■", "receipt back"], f: ["failed", "■", "failed after every retry"] };
function partBlocks(letters) {
  const span = el("span", "part-blocks");
  [...letters].forEach((c, i) => {
    const [cls, glyph, what] = BLOCK[c] || BLOCK.q;
    const b = el("span", `part-block ${cls}`, glyph);
    b.title = `Part ${i + 1}: ${what}`;
    span.append(b);
  });
  return span;
}

// What happened to our own line, in words and a tone (the status guide,
// #428; the desktop app's look::chat_status says the same).
function chatStatus(ticks, tries, via) {
  const t = ticks || "";
  const sent = tries > 1 ? `Sent ${tries} times` : "Sent";
  const by = { rf: "Delivered by radio", inet: "Delivered by internet", net: "Delivered by internet", lan: "Delivered on the local network" }[via] || "Delivered";
  if (t.includes("[all]")) return ["Delivered to everyone", "green", "✓"];
  if (t.includes("[ok]")) return [by, "green", "✓"];
  if (t.includes("[no]")) return [tries > 1 ? `Not delivered after ${tries} tries` : "Not delivered", "red", "⚠"];
  if (t.includes("[gw]")) return ["Passed to the hub by a gateway", "purple", "→"];
  if (t.includes("[rl]")) return ["Relayed, still waiting for a receipt", "amber", "…"];
  if (t.includes("[tx]")) return [`${sent}, waiting for a receipt`, "amber", "…"];
  if (t.includes("waiting on acks")) return ["Waiting for the last receipts", "amber", "…"];
  if (t.includes("[..]")) return ["Queued, waiting for a clear channel", "grey", "○"];
  return null;
}

// How another station's line reached us, quietly: "By radio · 12 dB".
function heardBy(l) {
  const how = { rf: "By radio", inet: "By internet", net: "By internet", lan: "On the local network" }[l.via] || "";
  const db = l.snr !== null && l.snr !== undefined ? `${Math.round(l.snr)} dB` : "";
  return [how, db].filter(Boolean).join(" · ");
}

// Two letters and a colour that stays the same for a callsign (mail).
function avatar(nick, mine) {
  const call = (nick || "").replace(/^[~#&]/, "");
  let h = 7;
  for (const c of call) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return el("span", mine ? "av" : `av c${h % 5}`, call.slice(0, 2).toUpperCase());
}

function lineNode(l) {
  const li = el("li", l.sys ? "sys" : l.mine ? (l.pending ? "mine pending" : "mine") : "");
  li.dataset.seq = l.seq;
  if (l.sys) {
    li.append(el("span", "when", lineWhen(l.when)), textNode(l.text));
    return li;
  }
  const body = el("div", "body");
  li.append(body);
  lineBody(body, l);
  return li;
}

function lineBody(li, l) {
  const head = el("span", "head");
  head.append(el("span", "when", lineWhen(l.when)), el("span", "nick", l.nick));
  li.append(head);
  // A long message sent as pieces (#365): one entry with a 1/3 badge and a
  // footer, amber while coming or going out, green when done, red when a
  // piece is missing. It turns red by itself if the rest never comes.
  let tone = l.parts_tone, footer = l.parts_footer;
  if (tone === "progress" && l.parts_late_at && Date.now() / 1000 >= l.parts_late_at) {
    tone = "missing";
    footer = l.parts_late_footer;
  }
  const blocks = l.mine && l.parts_blocks;
  // The words sit in a bubble (ours on the right in the accent, theirs on
  // the left in grey), as in the desktop app. modem73 keeps flat lines: its
  // CSS makes the bubble and the file row plain inline text again.
  const bubble = el("div", "bubble");
  if (l.parts_badge && !blocks) {
    if (!l.mine && tone !== "done") bubble.append(el("span", `parts-mark ${tone}`, tone === "missing" ? "⚠" : "⋯"));
    const badge = el("span", `parts-badge ${tone}`, l.parts_badge);
    badge.title = "One long message, sent as pieces";
    bubble.append(badge);
  }
  bubble.append(textNode(l.text));
  li.append(bubble);
  // File transfer: a solid bar and "3/15" (the station sends "[███░░] 3/15").
  if (l.progress) {
    // "[bar] 6/16" or, for a burst (#365), "[bar] 6/16 · 2 missing, resending".
    const n = /(\d+)\s*\/\s*(\d+)\s*(?:·\s*(.*))?$/.exec(l.progress);
    const bar = n ? cssBar(Number(n[1]) / Math.max(1, Number(n[2])), `${n[1]}/${n[2]}${n[3] ? ` ${n[3]}` : ""}`) : el("span", "bar", l.progress);
    bar.title = l.mine ? "Pieces the far station has receipted" : "Pieces received so far";
    const fileRow = el("div", "file-row");
    fileRow.append(bar);
    li.append(fileRow);
    // Our own file still going: Cancel stops it (QA #365 rc13).
    if (l.mine && l.msgid && !/\[(ok|all|no)\]/.test(l.ticks || "")) {
      const stop = el("button", "link", "Cancel");
      stop.type = "button";
      stop.title = "Stop sending this file: nothing more goes on the air, and the line shows [no]";
      stop.onclick = async () => {
        stop.disabled = true;
        try { await post("/api/chat/filecancel", { msgid: l.msgid }); } catch (err) { alert(err.message); stop.disabled = false; }
      };
      fileRow.append(stop);
    }
  }
  const marks = [];
  // [ok net] / [ok rf]: how the first receipt came back (#226).
  const route = l.via ? (l.via === "inet" ? "net" : l.via) : "";
  if (l.mine && l.ticks) marks.push(route ? l.ticks.replace(/\[(ok|all)\]/, `[$1 ${route}]`) : l.ticks);
  if (l.mine && l.tries > 1) marks.push(`[x${l.tries}]`);
  if (!l.mine && l.via) marks.push(`[${route}]`);
  if (!l.mine && l.snr !== null && l.snr !== undefined) marks.push(`${Math.round(l.snr)} dB`);
  let row = null; // a long message's status row, which can take the time
  const m = marks.length
    ? el("span", `marks${/\[(ok|all)/.test(l.ticks) ? " ok" : /\[no\]/.test(l.ticks) ? " no" : ""}`, marks.join(" "))
    : null;
  if (footer) {
    // A long message (#365, Tobias's pick B for rc5): its marks and
    // progress on one right-aligned row under the text, the same on a phone.
    row = el("div", "status-row");
    if (m) row.append(m);
    if (blocks) row.append(partBlocks(l.parts_blocks));
    row.append(el("span", `parts-foot ${tone}`, footer.trim()));
    li.append(row);
  } else if (m) {
    li.append(m);
  }
  // Under the bubble: what happened to it, then the time ("✓ Delivered by
  // radio · 09:06"), as the desktop app shows it.
  const meta = el("div", "meta");
  if (l.mine && !l.progress) {
    const st = chatStatus(l.ticks, l.tries, l.via);
    if (st && !(footer && blocks)) meta.append(el("span", `status-words tone-${st[1]}`, `${st[2]} ${st[0]}`));
  } else if (!l.mine) {
    const heard = heardBy(l);
    if (heard) meta.append(el("span", "heard-words", heard));
  }
  const when = lineWhen(l.when);
  if (when && !meta.childElementCount && row) row.append(el("span", "meta-when", `· ${when}`));
  else if (when) meta.append(el("span", "meta-when", meta.childElementCount ? `· ${when}` : when));
  if (meta.childElementCount) li.append(meta);
}

function nearBottom() {
  const ol = $("lines");
  return ol.scrollTop + ol.clientHeight >= ol.scrollHeight - 40;
}

function drawLines(jump) {
  const ol = $("lines");
  const lines = [...conv(chat.active).values()].sort((a, b) => a.seq - b.seq);
  // Other stations' names show over their bubbles in a group only.
  ol.classList.toggle("room", /^[#&]/.test(chat.active));
  ol.replaceChildren(...lines.map(lineNode));
  if (!lines.length) ol.append(el("li", "sys", chat.up ? "No messages yet." : "Waiting for the station…"));
  if (jump) ol.scrollTop = ol.scrollHeight;
}

// A long message still arriving turns red by itself once its pieces stop
// coming (#365): redraw while one is on screen.
setInterval(() => {
  if (document.querySelector(".lines .parts-foot.progress")) drawLines(false);
}, 15000);

function drawLine(l) {
  const ol = $("lines");
  const stick = nearBottom();
  const old = ol.querySelector(`li[data-seq="${l.seq}"]`);
  if (old) {
    old.replaceWith(lineNode(l));
    return;
  }
  const empty = ol.querySelector("li:not([data-seq])");
  if (empty) empty.remove();
  ol.append(lineNode(l));
  if (stick || l.mine) ol.scrollTop = ol.scrollHeight;
}

// A group can be left (the others are told); a direct chat can be deleted.
// Both take it off the list with its history. #bulletin stays.
function isGroup(id) { return id.startsWith("#") || id.startsWith("&"); }

function drawRemove() {
  const b = $("conv-remove");
  const id = chat.active;
  b.hidden = id.toLowerCase() === "#bulletin";
  b.textContent = isGroup(id) ? "Leave group" : "Delete chat";
  b.title = isGroup(id)
    ? "Leave this group: the other members are told, and it goes from this list with its history."
    : "Delete this chat and its history from this station. A new message from them opens it again.";
}

$("conv-remove").onclick = async () => {
  const id = chat.active;
  const ask = isGroup(id)
    ? `Leave ${id}? The other members are told you left, and the group and its messages go from this station. You can join again later.`
    : `Delete the chat with ${id}? Its messages go from this station. They keep their copy.`;
  if (!confirm(ask)) return;
  try {
    await post("/api/chat/remove", { conv: id });
    forget(id);
    $("chat-note").textContent = isGroup(id) ? `Left ${id}.` : `Deleted the chat with ${id}.`;
  } catch (err) {
    $("chat-note").textContent = err.message;
  }
};

function forget(id) {
  chat.convs.delete(id);
  chat.order = chat.order.filter((c) => c !== id);
  chat.unread.delete(id);
  if (chat.active === id) {
    openConv("#bulletin");
    document.body.classList.remove("in-conv");
  } else {
    drawConvs();
  }
}

// Files go to one station only: the button shows in direct chats. Also
// on load, when the page comes back to the direct chat it last showed.
function drawAttach() {
  const id = chat.active;
  $("attach").hidden = id.startsWith("#") || id.startsWith("&");
}

function openConv(id) {
  chat.active = id;
  chat.unread.delete(id);
  $("conv-title").textContent = id;
  drawRemove();
  drawLock();
  drawLockBar();
  document.body.classList.add("in-conv");
  $("chat-note").textContent = "";
  drawAttach();
  drawConvs();
  drawLines(true);
  try { localStorage.setItem("wcr-conv", id); } catch (_) { /* private mode */ }
}

$("back").onclick = () => document.body.classList.remove("in-conv");

$("open-form").onsubmit = async (e) => {
  e.preventDefault();
  const raw = $("open-to").value.trim();
  if (!raw) return;
  try {
    if (raw.startsWith("#")) {
      const r = await post("/api/chat/join", { channel: raw });
      conv(r.channel);
      touch(r.channel);
      openConv(r.channel);
    } else {
      openDm(raw);
    }
    $("open-to").value = "";
  } catch (err) {
    $("chat-note").textContent = err.message;
  }
};

// A callsign clicked in a heard list (#403): "Open a private chat with
// CALL?" first, or straight there when that chat is already open.
function askOpenDm(call) {
  const id = call.trim().toUpperCase();
  if (chat.order.includes(id)) { openDm(id); return; }
  askChat(id, () => openDm(id));
}

function openDm(call) {
  const id = call.trim().toUpperCase();
  conv(id);
  touch(id);
  showTab("chat");
  openConv(id);
  $("text").focus();
}

async function sendNow() {
  const text = $("text").value.trim();
  if (!text) return;
  $("send").disabled = true;
  try {
    const sentAt = Date.now();
    await post("/api/chat/send", { to: chat.active, text });
    // The station echoes our line at once; nothing within 3 s means the
    // live stream is gone, so start it again (checkStream).
    setTimeout(() => { if (heardAt < sentAt) connect(); }, 3000);
    $("text").value = "";
    growText();
    $("chat-note").textContent = "";
  } catch (err) {
    $("chat-note").textContent = err.message;
  } finally {
    $("send").disabled = !chat.up;
  }
}

$("compose").onsubmit = (e) => { e.preventDefault(); sendNow(); };

// A small file for a direct chat. The station checks the preset and answers
// in the note line if it cannot send it (pictures go on vhf-fast only).
const FILE_MAX = 4096;
const PICTURE_MAX = 8192; // vhf-fast only
let chatPreset = ""; // the station's preset, from /api/stations

// Why a chat file is too big, saying which preset this is and what
// vhf-fast allows (QA #365 rc13: "(pictures 8 KB, on vhf-fast)" read as if
// the station were on vhf-fast already).
function chatTooBig(name, size) {
  const head = `${name} is ${(size / 1024).toFixed(1)} KB`;
  if (chatPreset === "vhf-fast") {
    return `${head}: chat files go up to 4 KB (pictures are shrunk to 8 KB). For a bigger file, attach it to a mail: up to 512 KB on vhf-fast.`;
  }
  const on = chatPreset ? ` on ${chatPreset}` : "";
  return `${head}: chat files go up to 4 KB${on}. On vhf-fast, pictures go up to 8 KB and a mail can carry files up to 512 KB.`;
}

// Read a picture the person picked. createImageBitmap needs no URL; the
// <img> fallback loads a blob: URL, which the page policy allows (QA #365).
async function readPicture(f) {
  if (window.createImageBitmap) {
    try {
      const b = await createImageBitmap(f, { imageOrientation: "from-image" });
      return { img: b, w: b.width, h: b.height, done: () => b.close() };
    } catch (_) { /* fall back to <img>, e.g. HEIC on older Safari */ }
  }
  const url = URL.createObjectURL(f);
  try {
    const img = await new Promise((ok, bad) => {
      const i = new Image();
      i.onload = () => ok(i);
      i.onerror = () => bad(new Error(`${f.name} could not be read as a picture.`));
      i.src = url;
    });
    return { img, w: img.naturalWidth, h: img.naturalHeight, done: () => {} };
  } finally {
    URL.revokeObjectURL(url);
  }
}

// Shrink a picture in the browser until it fits: smaller, then lower JPEG
// quality, like the station does. The browser reads phone formats (HEIC on
// an iPhone) and turns the photo the right way up.
async function shrinkPicture(f, max) {
  const pic = await readPicture(f);
  try {
    const img = pic.img;
    const w0 = pic.w, h0 = pic.h;
    const longest = Math.max(w0, h0);
    const c = document.createElement("canvas");
    // Like the station: 640 px for small limits, 1024 px for a big mail.
    const start = max > 64 * 1024 ? 1024 : 640;
    for (let side = Math.min(longest, start); side >= 40; side = Math.floor(side * 0.85)) {
      const k = side / longest;
      c.width = Math.max(1, Math.round(w0 * k));
      c.height = Math.max(1, Math.round(h0 * k));
      c.getContext("2d").drawImage(img, 0, 0, c.width, c.height);
      for (const q of [0.75, 0.6, 0.45, 0.35]) {
        const b = await new Promise((r) => c.toBlob(r, "image/jpeg", q));
        if (b && b.size <= max) return { blob: b, w: c.width, h: c.height };
      }
    }
    throw new Error(`${f.name} would not shrink small enough to send.`);
  } finally {
    pic.done();
  }
}

$("attach").onclick = () => $("attach-file").click();
$("attach-file").onchange = async () => {
  let f = $("attach-file").files[0];
  $("attach-file").value = "";
  if (!f) return;
  let name = f.name;
  let note = "";
  // The preset may have changed since the page loaded.
  try { chatPreset = (await getJson("/api/stations")).preset || chatPreset; } catch (_) { /* keep the last */ }
  const picture = f.type.startsWith("image/");
  if (picture && chatPreset && chatPreset !== "vhf-fast") {
    $("chat-note").textContent = `Pictures go in chat on vhf-fast only (shrunk to 8 KB); this station is on ${chatPreset}.`;
    return;
  }
  try {
    if (picture && f.size > PICTURE_MAX) {
      const s = await shrinkPicture(f, PICTURE_MAX);
      note = `${name} shrunk from ${(f.size / 1024).toFixed(1)} KB to ${s.w}×${s.h}.`;
      name = name.replace(/\.[^.]*$/, "") + ".jpg";
      f = s.blob;
    }
  } catch (err) {
    $("chat-note").textContent = err.message;
    return;
  }
  if (f.size > PICTURE_MAX || (!picture && f.size > FILE_MAX)) {
    $("chat-note").textContent = chatTooBig(name, f.size);
    return;
  }
  const buf = new Uint8Array(await f.arrayBuffer());
  let bin = "";
  for (const b of buf) bin += String.fromCharCode(b);
  try {
    await post("/api/chat/file", { to: chat.active, name, data: btoa(bin) });
    $("chat-note").textContent = note;
  } catch (err) {
    $("chat-note").textContent = err.message;
  }
};
// The message box starts one line high and grows with what you type, up
// to its CSS max-height (then it scrolls). The newest line stays in view.
function growText() {
  const t = $("text"), lines = $("lines");
  const atEnd = lines.scrollHeight - lines.scrollTop - lines.clientHeight < 8;
  t.style.height = "auto";
  t.style.height = `${t.scrollHeight + t.offsetHeight - t.clientHeight}px`;
  if (atEnd) lines.scrollTop = lines.scrollHeight;
}
$("text").addEventListener("input", growText);
$("text").addEventListener("keydown", (e) => {
  // Enter sends on a keyboard; Shift+Enter is a new line.
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); sendNow(); }
});

let stream = null;
let heardAt = 0; // when the stream last said anything (a line or the 15 s ping)
function connect() {
  if (stream) stream.close();
  heardAt = Date.now();
  stream = new EventSource("/api/events");
  stream.onopen = () => { heardAt = Date.now(); };
  stream.onmessage = (m) => {
    heardAt = Date.now();
    try { onEvent(JSON.parse(m.data)); } catch (_) { /* ignore a bad event */ }
  };
  stream.onerror = async () => {
    setLink(false);
    // EventSource retries by itself; a logged-out page goes to the login.
    const r = await fetch("/api/stations").catch(() => null);
    if (r && r.status === 401) location.href = "/login";
  };
}

// A phone can drop the live stream without telling the page: the screen
// locks while a file comes in, or opening a received photo leaves Safari.
// Then new lines (our own reply too) only showed after a refresh. The
// station pings every 15 s, so a stream that is closed or silent for 40 s
// is started again; its first event redraws the whole chat.
function checkStream() {
  if (!stream || stream.readyState === EventSource.CLOSED || Date.now() - heardAt > 40000) connect();
}
setInterval(checkStream, 5000);
document.addEventListener("visibilitychange", () => { if (!document.hidden) checkStream(); });
window.addEventListener("pageshow", (e) => { if (e.persisted) connect(); });

// ---------- mail ----------
let mailMode = "";
let mailRows = [];
let openMail = null;
let mailFolder = "inbox";
try { mailFolder = localStorage.getItem("wcr-mail-folder") || "inbox"; } catch (_) { /* private mode */ }
if (!["inbox", "outbox", "sent"].includes(mailFolder)) mailFolder = "inbox";

// A short time for the list, as mail clients show it: the time today, the
// weekday this week, the date before that.
function shortWhen(ts) {
  if (!ts) return "";
  const d = new Date(ts * 1000);
  const now = new Date();
  if (d.toDateString() === now.toDateString()) {
    return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
  }
  if (now - d < 6 * 86400 * 1000 && now > d) return d.toLocaleDateString([], { weekday: "short" });
  return d.toLocaleDateString([], { day: "numeric", month: "short" });
}

// The whole date and time, for an open mail.
function longWhen(ts) {
  if (!ts) return "";
  const d = new Date(ts * 1000);
  const day = d.toLocaleDateString([], { weekday: "short", day: "numeric", month: "short", year: d.getFullYear() === new Date().getFullYear() ? undefined : "numeric" });
  return `${day}, ${d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false })}`;
}

// The first words of a mail, on one line, for the list.
function snippet(body) {
  return (body || "").replace(/\s+/g, " ").trim().slice(0, 160);
}

// A small line icon (the clip in the list).
function clipIcon() {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("class", "ic clip");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", "M21 11.5l-8.6 8.6a5.5 5.5 0 0 1-7.8-7.8l8.6-8.6a3.7 3.7 0 0 1 5.2 5.2l-8.6 8.6a1.8 1.8 0 0 1-2.6-2.6l7.9-7.9");
  svg.append(path);
  return svg;
}

function chip(st) {
  const c = el("span", `chip ${st.key || "queued"}`, st.label || "?");
  c.title = st.reason || st.line || "";
  c.setAttribute("aria-label", `${st.mark || ""} ${st.label || ""}`.trim());
  return c;
}

// A solid progress bar: a track, a fill as wide as `fraction`, and a label
// (the percent unless given). Block characters dithered in some fonts (#365).
function cssBar(fraction, label) {
  const f = Math.min(1, Math.max(0, Number(fraction) || 0));
  const wrap = el("span", "pbar");
  const track = el("span", "track");
  const fill = el("span", "fill");
  fill.style.width = `${(f * 100).toFixed(1)}%`;
  track.append(fill);
  wrap.append(track, el("span", "label", label === undefined ? `${Math.round(f * 100)}%` : label));
  return wrap;
}

// How far an outgoing radio mail is: chunks the gateway has receipted, and
// for a big mail the chunks keyed so far, frame by frame (#365).
function sendBar(m) {
  if (m.folder !== "outbox" || !(m.chunks > 0)) return null;
  if (m.state === "gateway") return cssBar(1);
  if (m.state !== "tx" && m.state !== "queued") return null;
  const have = String(m.got || "").split(",").filter((x) => /^\d+$/.test(x.trim())).length;
  const keyed = Math.min(m.chunks, m.keyed || 0);
  // Between two blocks by [rf] duty: the radio rests so it does not overheat.
  const rest = /^resting:(\d+)/.exec(m.detail || "");
  if (rest) return cssBar(have / m.chunks, `Resting radio ${rest[1]} s, gateway has ${have}/${m.chunks}`);
  if (keyed > have) {
    return cssBar(keyed / m.chunks, `${keyed}/${m.chunks} sent, gateway has ${have}`);
  }
  return cssBar(have / m.chunks, `${Math.round((100 * have) / m.chunks)}% ${have}/${m.chunks}`);
}

// A radio mail still on its way can be stopped (#365).
function cancellable(m) {
  return m.folder === "outbox" && m.ack && ["queued", "tx", "locating"].includes(m.state);
}

// The Radio+ Get under way, or the mail it fetched (click to open).
function drawGet(get, rows) {
  const p = $("mail-get");
  p.replaceChildren();
  const g = get || {};
  const subject = g.subject || "mail";
  if (g.state === "asking" || g.state === "receiving") {
    const part = g.state === "receiving" && g.total > 0 ? g.got / g.total : 0;
    const words = g.state === "receiving" ? `chunks ${g.got} of ${g.total}` : "asking the gateway…";
    p.append(`Getting ${subject} `, cssBar(0.1 + 0.85 * part), ` ${words}`);
  } else if (g.state === "fetched" && g.mail_id && rows.some((r) => r.id === g.mail_id && r.unread)) {
    const a = el("button", "quiet", "Open");
    a.type = "button";
    a.onclick = () => showMail(g.mail_id);
    p.append(`Fetched ${subject} `, cssBar(1), " ", a);
  }
  p.hidden = !p.childNodes.length;
}

async function loadMail() {
  const folder = mailFolder;
  drawFolders();
  $("check-mail").hidden = !(folder === "inbox" && mailMode === "radio-plus");
  let d;
  try {
    d = await getJson(`/api/mail?folder=${folder}`);
  } catch (err) {
    $("mail-list").replaceChildren(el("li", "empty", err.message));
    return;
  }
  mailRows = d.rows || [];
  // What can be attached here. A preset or mode change checks the picked
  // files again, both ways, so Send opens up without picking them again
  // (QA #365 rc12; rc13: the limit never reached this page before).
  if (d.attach && JSON.stringify(d.attach) !== JSON.stringify(attach)) {
    attach = d.attach;
    recheckMailFiles();
  }
  // Why mail cannot go (for example Radio+ with no mail gateway), or the
  // Radio+ gateway in use (#274, #275).
  const note = $("mail-note");
  // A gateway shows a mail coming in over the radio, chunk by chunk (#365).
  const rx = d.receiving;
  const rxLine = rx ? `Receiving mail from ${rx.from}: chunk ${rx.have} of ${rx.total}` : "";
  note.textContent = d.block || [d.gateway_line ? `Mail gateway: ${d.gateway_line}` : "", rxLine].filter(Boolean).join(" · ");
  note.className = d.block ? "small warn mail-note" : "small dim mail-note";
  const unread = Number(d.unread) || 0;
  $("count-inbox").textContent = unread ? String(unread) : "";
  $("count-inbox").title = unread ? `${unread} unread` : "";
  note.hidden = !note.textContent;
  drawGet(folder === "inbox" ? d.get : null, mailRows);
  const ul = $("mail-list");
  ul.replaceChildren();
  mailRowIds = new Map();
  // Radio+ headers waiting at the gateway: only the header came over the
  // radio, Get pulls the mail itself in.
  for (const w of d.waiting || []) {
    const li = el("li", "waiting unread");
    const get = el("button", "quiet get", "Get");
    get.type = "button";
    get.title = "Pull this mail in over the radio through the gateway";
    get.onclick = async () => {
      get.disabled = true;
      try { await post("/api/mail/get", { ids: [w.id] }); } catch (err) { alert(err.message); }
      loadMail();
    };
    li.append(
      el("span", "m-from", w.from_addr || ""),
      get,
      el("span", "m-subj", w.subject || "(no subject)"),
      el("span", "chip waiting", "Waiting"),
      el("span", "m-snip", `Header only${w.bytes ? `, ${kb(w.bytes)}` : ""}, waiting at the gateway`),
    );
    ul.append(li);
  }
  if (!mailRows.length && !(d.waiting || []).length) {
    ul.append(el("li", "empty", folder === "inbox" ? "No mail yet." : `Nothing in ${FOLDER_NAMES[folder]}.`));
  }
  for (const m of mailRows) {
    const cls = [m.unread ? "unread" : "", openMail && openMail.id === m.id ? "active" : ""].filter(Boolean).join(" ");
    const li = el("li", cls);
    const via = (m.via || []).at(-1);
    const who = folder === "inbox" ? m.from_addr : `To ${m.to_addr}`;
    const subj = el("span", "m-subj", m.subject || "(no subject)");
    if ((m.files || []).length) {
      const clip = clipIcon();
      const t = document.createElementNS("http://www.w3.org/2000/svg", "title");
      t.textContent = (m.files || []).map((f) => f.name).join(", ");
      clip.append(t);
      subj.append(clip);
    }
    li.append(el("span", "m-from", who), el("span", "m-when", shortWhen(m.ts)), subj);
    // A received mail needs no chip: it says nothing the Inbox does not.
    if (!quietChip(m.status)) li.append(chip(m.status || {}));
    const snip = [folder !== "inbox" && via ? `via ${via.gateway}` : "", snippet(m.body)].filter(Boolean).join(" · ");
    if (snip) li.append(el("span", "m-snip", snip));
    const bar = sendBar(m);
    if (bar) {
      bar.classList.add("m-bar");
      if (m.state === "tx") bar.classList.add("tx");
      li.append(bar);
    }
    mailRowIds.set(m.id, li);
    li.tabIndex = 0;
    li.setAttribute("role", "button");
    li.onclick = () => showMail(m.id);
    li.onkeydown = (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); showMail(m.id); } };
    ul.append(li);
  }
  if (openMail) {
    const fresh = mailRows.find((r) => r.id === openMail.id);
    if (fresh) drawMail(fresh);
  }
}

// The reading pane shows nothing picked, a mail, or the New mail form.
// Phones show one pane at a time: the list, or the pane (body.in-mail).
function mailPane(which) {
  $("mail-empty").hidden = which !== "home";
  $("mail-view").hidden = which !== "view";
  $("mail-form").hidden = which !== "form";
  document.body.classList.toggle("in-mail", which !== "home");
  if (which !== "view") {
    openMail = null;
    for (const li of $("mail-list").children) li.classList.remove("active");
  }
  window.scrollTo(0, 0);
}

// The folder list: the open folder marked, its name over the list.
function drawFolders() {
  for (const b of document.querySelectorAll(".folders [data-folder]")) {
    if (b.dataset.folder === mailFolder) b.setAttribute("aria-current", "true");
    else b.removeAttribute("aria-current");
  }
  $("folder-title").textContent = FOLDER_NAMES[mailFolder];
}

function openFolder(folder) {
  mailFolder = folder;
  try { localStorage.setItem("wcr-mail-folder", folder); } catch (_) { /* private mode */ }
  mailPane("home");
  loadMail();
}
for (const b of document.querySelectorAll(".folders [data-folder]")) b.onclick = () => openFolder(b.dataset.folder);

const quietChip = (st) => !st || st.key === "received";
const FOLDER_NAMES = { inbox: "Inbox", outbox: "Outbox", sent: "Sent" };

const STAGES = { locate: "finding a mail gateway", air: "on air", gateway: "at the gateway", sent: "sent (Resend took it)", report: "delivery report", failed: "failed", fetched: "fetched", keyed: "burst keyed" };

function drawMail(m) {
  openMail = m;
  $("mail-close").textContent = `‹ ${FOLDER_NAMES[mailFolder] || "Back"}`;
  $("mv-subject").textContent = m.subject || "(no subject)";
  const av = avatar((m.from_addr || "?").split("@")[0], m.folder !== "inbox");
  $("mv-av").className = av.className;
  $("mv-av").textContent = av.textContent;
  $("mv-from").textContent = m.from_addr || "";
  $("mv-when").textContent = longWhen(m.ts);
  $("mv-to").textContent = m.to_addr || "";
  $("mv-sealed").textContent = m.sealed ? " · \u{1f512} encrypted over the radio" : "";
  for (const li of $("mail-list").children) li.classList.toggle("active", li === mailRowFor(m.id));
  const st = m.status || {};
  const p = $("mv-status");
  p.replaceChildren();
  if (!quietChip(st)) p.append(chip(st), document.createTextNode(` ${st.word || ""}`));
  if (st.reason) p.append(el("span", "dim small block", st.reason));
  const bar = sendBar(m);
  if (bar) {
    bar.classList.add("block");
    if (m.state === "tx") bar.classList.add("tx");
    p.append(bar);
  }
  const steps = (m.hops || []).map((h) => ({ ts: h.ts, text: STAGES[h.stage] || h.stage }))
    .concat((m.via || []).map((v) => ({ ts: v.ts, text: `via gateway ${v.gateway}` })))
    .sort((a, b) => a.ts - b.ts);
  $("mv-hops").replaceChildren(...steps.map((h) => el("li", "", `${clock(h.ts)} ${h.text}`)));
  $("mv-body").textContent = m.body || "";
  const files = m.files || [];
  $("mv-files").hidden = !files.length;
  $("mv-files").replaceChildren(...files.map((f) => {
    const li = el("li", "file-card");
    li.append(el("span", "file-ic", (f.name.split(".").pop() || "").slice(0, 4).toUpperCase()));
    const what = el("span", "file-what");
    what.append(el("span", "file-name", f.name), el("span", "file-size dim small", kb(f.size)));
    li.append(what);
    if (f.path) {
      const a = document.createElement("a");
      a.href = `/api/chat/received?path=${encodeURIComponent(f.path)}`;
      a.className = "file-get";
      a.textContent = "Download";
      a.title = "Download this file from the station";
      a.setAttribute("download", "");
      li.append(a);
    }
    return li;
  }));
  $("mail-retry").hidden = !st.retry;
  $("mail-stop").hidden = !cancellable(m);
  $("mail-reply").hidden = m.folder !== "inbox";
}

// The list row of mail `id`, to mark it as the open one.
let mailRowIds = new Map();
function mailRowFor(id) {
  return mailRowIds.get(id) || null;
}

async function showMail(id) {
  try {
    drawMail(await getJson(`/api/mail/open?id=${encodeURIComponent(id)}`));
    mailPane("view");
  } catch (err) {
    alert(err.message);
  }
}

$("mail-close").onclick = () => { mailPane("home"); loadMail(); };
$("mail-delete").onclick = async () => {
  if (!openMail || !confirm("Delete this mail from the station?")) return;
  try { await post("/api/mail/delete", { id: openMail.id }); } catch (err) { alert(err.message); return; }
  mailPane("home");
  loadMail();
};
$("mail-retry").onclick = async () => {
  if (!openMail) return;
  try { await post("/api/mail/retry", { id: openMail.id }); } catch (err) { alert(err.message); }
  loadMail();
};
$("mail-stop").onclick = async () => {
  if (!openMail) return;
  $("mail-stop").disabled = true;
  try { await post("/api/mail/cancel", { id: openMail.id }); } catch (err) { alert(err.message); }
  $("mail-stop").disabled = false;
  loadMail();
};
$("mail-reply").onclick = () => {
  if (!openMail) return;
  const subj = openMail.subject || "";
  newMail(openMail.from_addr, /^re:/i.test(subj) ? subj : `Re: ${subj}`);
};
$("check-mail").onclick = async () => {
  $("check-mail").disabled = true;
  try { await post("/api/mail/check"); } catch (err) { alert(err.message); }
  $("check-mail").disabled = false;
  loadMail();
};

function newMail(to, subject) {
  mailPane("form");
  $("m-title").textContent = to ? "Reply" : "New mail";
  $("m-to").value = to || "";
  $("m-subject").value = subject || "";
  $("m-body").value = "";
  mailPicks = [];
  mailSealed = null;
  drawMailFiles();
  loadEnc();
  (to ? $("m-body") : $("m-to")).focus();
}
$("new-mail").onclick = () => newMail("", "");

// The mail's files, in order (QA #365 rc13: a second file used to replace
// the first). A big picture is shrunk here in the browser (phone photo
// formats work); the station checks again on Send. A file that does not
// fit stays on its own line with why, and blocks Send until it is removed:
// a mail never goes without a file quietly (QA #365).
let attach = { max: 512 * 1024, line: "", no_files_on: "" }; // the station says
let mailPicks = []; // { source: File, name, size, data (base64) | null, refused }
const kb = (n) => (n < 1000 ? `${n} B` : `${(n / 1024).toFixed(1)} KB`);
const usedBytes = () => mailPicks.reduce((n, p) => n + (p.data ? p.size : 0), 0);

// Why a file is not attached; the same words as the station's
// attach::Limit::refusal.
function refusalText(name, size, used) {
  if (attach.no_files_on) {
    return `${name} can't go on ${attach.no_files_on}: files go with mail over the radio on vhf-fast only. Switch to vhf-fast (2 m or 70 cm, needs a steady link of about 10 dB) to send files up to 512 KB.`;
  }
  if (!used || size > attach.max) return `${name} is ${kb(size)}, over the 512 KB limit for a mail.`;
  return `${name} (${kb(size)}) would take this mail's files over 512 KB (${kb(used)} attached already).`;
}

async function readPick(f, used) {
  const pick = { source: f, name: f.name, size: f.size, data: null, refused: "" };
  const room = attach.max - used;
  try {
    if (room > 1024 && f.type.startsWith("image/") && f.size > room) {
      const s = await shrinkPicture(f, room);
      pick.note = ` shrunk to ${s.w}×${s.h}`;
      pick.name = f.name.replace(/\.[^.]*$/, "") + ".jpg";
      f = s.blob;
      pick.size = f.size;
    }
  } catch (err) {
    pick.refused = err.message;
    return pick;
  }
  if (f.size > room) {
    pick.refused = refusalText(pick.name, f.size, used);
    return pick;
  }
  const buf = new Uint8Array(await f.arrayBuffer());
  let bin = "";
  for (let i = 0; i < buf.length; i += 0x8000) {
    bin += String.fromCharCode.apply(null, buf.subarray(i, i + 0x8000));
  }
  pick.data = btoa(bin);
  return pick;
}

async function recheckMailFiles() {
  const sources = mailPicks.map((p) => p.source);
  mailPicks = [];
  for (const f of sources) mailPicks.push(await readPick(f, usedBytes()));
  drawMailFiles();
}

// One line per file, and one message: a refused file's line says why (the
// only orange text), the grey limit line shows only while nothing is
// refused, and the note beside Send lists what is still missing (QA #365
// rc13 items 5 and 6).
function drawMailFiles() {
  const ul = $("m-files");
  ul.replaceChildren(...mailPicks.map((p, i) => {
    const li = el("li");
    li.append(p.data
      ? el("span", "", `📎 ${p.name} (${kb(p.size)})${p.note || ""}`)
      : el("span", "refused", `✗ Not attached: ${p.refused}`));
    const rm = el("button", "quiet", "Remove");
    rm.type = "button";
    rm.onclick = () => { mailPicks.splice(i, 1); recheckMailFiles(); };
    li.append(rm);
    return li;
  }));
  ul.hidden = !mailPicks.length;
  const refused = mailPicks.some((p) => !p.data);
  $("m-limit").textContent = attach.line || "";
  $("m-limit").hidden = refused || !attach.line;
  $("m-attach").querySelector(".label").textContent = mailPicks.length ? "Attach more" : "Attach files";
  updateMailSend();
}

// Send stays off until every file fits (or none), there is an address and
// a subject. The note lists everything still missing at once (QA #365
// rc13 item 6); the same words as the station's mail::send_missing.
function andList(items) {
  return items.length < 2 ? items.join("") : `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`;
}
function mailMissing() {
  const todo = [];
  const refused = mailPicks.filter((p) => !p.data).map((p) => p.name);
  if (refused.length) todo.push(`remove ${andList(refused)}`);
  const to = $("m-to").value.trim();
  if (!to) todo.push("add an email address in To");
  else if (!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(to)) todo.push("make To a whole address, like name@example.com");
  if (!$("m-subject").value.trim()) todo.push("add a subject");
  return todo.length ? `To send: ${andList(todo)}.` : "";
}
function updateMailSend() {
  const why = mailMissing();
  $("m-send").disabled = !!why;
  const note = $("m-note");
  note.className = "small note hint";
  note.textContent = why;
}
$("m-to").addEventListener("input", updateMailSend);
$("m-subject").addEventListener("input", updateMailSend);
$("m-attach").onclick = () => $("m-attach-file").click();
$("m-attach-file").onchange = async () => {
  const picked = [...$("m-attach-file").files];
  $("m-attach-file").value = "";
  for (const f of picked) mailPicks.push(await readPick(f, usedBytes()));
  drawMailFiles();
};
$("m-cancel").onclick = () => mailPane("home");
$("mail-form").onsubmit = async (e) => {
  e.preventDefault();
  const why = mailMissing();
  if (why) {
    $("m-note").textContent = why;
    return;
  }
  $("m-note").textContent = "Sending…";
  try {
    const send = {
      to: $("m-to").value.trim(),
      subject: $("m-subject").value,
      body: $("m-body").value,
      files: mailPicks.map((p) => ({ name: p.name, data: p.data })),
      sealed: mailMode === "radio-plus" ? mailSealed : null,
    };
    await post("/api/mail/send", send);
    openFolder("outbox");
  } catch (err) {
    $("m-note").className = "small note warn";
    $("m-note").textContent = err.message;
  }
};

// ---------- stations ----------
async function loadStations() {
  let d;
  try {
    d = await getJson("/api/stations");
  } catch (err) {
    $("heard").replaceChildren(el("li", "empty", err.message));
    return;
  }
  mailMode = d.mode || "";
  chatPreset = d.preset || "";
  $("check-mail").hidden = !(mailFolder === "inbox" && mailMode === "radio-plus");
  const ul = $("heard");
  ul.replaceChildren();
  if (!d.heard.length) ul.append(el("li", "empty", d.me ? "Nobody heard yet." : "Station stopped."));
  for (const h of d.heard) {
    const li = el("li");
    const snr = h.snr === null || h.snr === undefined ? "" : ` ${Math.round(h.snr)} dB`;
    const age = h.last_heard ? ago(Math.max(0, d.now - h.last_heard)) : "";
    const what = el("span", "what");
    // The callsign asks to open a private chat with that station (#403).
    const call = el("button", "subject call-link", `${h.callsign}${h.gateway ? " (gateway)" : ""}`);
    call.type = "button";
    call.title = `Open a private chat with ${h.callsign}`;
    call.onclick = () => askOpenDm(h.callsign);
    what.append(
      call,
      el("span", "who", `${h.band || (h.medium === "inet" ? "internet" : h.medium) || ""}${snr}${h.grid ? ` · ${h.grid}` : ""}`),
    );
    const msg = el("button", "quiet", "Message");
    msg.type = "button";
    msg.onclick = () => openDm(h.callsign);
    li.append(el("span", "when", age), what, msg);
    ul.append(li);
  }
}

// ---------- on the air (#243) ----------
// Every frame heard or sent, read only. Reply opens a separate DM with
// that station; nothing is ever posted into the monitor or anyone else's chat.
const KIND_WORD = { file: "file", dm: "DM", bulletin: "bulletin", group: "group", receipt: "receipt", beacon: "beacon", mail: "mail", status: "status", form: "form", checkin: "check-in", ping: "ping" };
const FILTER = {
  all: () => true,
  chat: (r) => ["dm", "bulletin", "group", "form", "checkin", "status", "file"].includes(r.kind),
  receipt: (r) => r.kind === "receipt",
  beacon: (r) => r.kind === "beacon",
  mail: (r) => r.kind === "mail",
};
let traffic = [], trafficLast = 0, trafficFilter = "all", trafficBusy = false;

function trafficRow(r) {
  const li = el("li", r.dir);
  const t = new Date(r.ts * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
  li.append(el("span", "t-time", t), el("span", `chip k-${r.kind}`, KIND_WORD[r.kind] || r.kind));
  const who = el("span", "t-who");
  // A frame we keyed is ours even when it names no sender (#266).
  who.append(document.createTextNode(r.from || (r.dir === "sent" && !r.relayed && chat.me) || "?"));
  if (r.to) who.append(el("span", "dir", " → "), document.createTextNode(r.to));
  li.append(who);
  const side = el("span", "t-side");
  if (typeof r.snr === "number") side.append(el("span", r.snr >= 10 ? "up" : r.snr >= 6 ? "amber" : "down", `${r.snr.toFixed(0)} dB`));
  if (r.bytes) side.append(el("span", "dim", `${r.bytes} B`));
  side.append(document.createTextNode(r.via === "rf" ? (r.relayed ? "relayed rf" : r.dir === "sent" ? "sent rf" : "rf") : r.via === "inet" ? "internet" : r.via));
  const chatty = ["dm", "bulletin", "group", "checkin", "status", "form"].includes(r.kind);
  const station = r.dir === "sent" ? (r.kind === "dm" ? r.to : "") : r.from;
  if (chatty && station && /^[A-Z0-9]{3,}(\/[A-Z0-9]+)?$/i.test(station) && station.toUpperCase() !== (chat.me || "").toUpperCase()) {
    const b = el("button", "link", "Reply");
    b.type = "button";
    b.title = `Open a direct chat with ${station}`;
    b.onclick = () => openDm(station);
    side.append(b);
  }
  li.append(side);
  if (r.text) li.append(el("span", ["dm", "bulletin", "group", "file"].includes(r.kind) ? "t-text" : "t-text dim", r.text));
  return li;
}

function drawTraffic() {
  const rows = traffic.filter(FILTER[trafficFilter]).slice(-80).reverse();
  const list = $("traffic");
  list.replaceChildren();
  if (!rows.length) list.append(el("li", "empty", traffic.length ? "Nothing of this kind yet." : "Nothing heard or sent since the station started."));
  for (const r of rows) list.append(trafficRow(r));
  $("traffic-count").textContent = traffic.length ? `${traffic.length} frames` : "";
}

async function trafficTick() {
  if (trafficBusy) return;
  trafficBusy = true;
  try {
    const d = await getJson(`/api/traffic?since=${trafficLast}`);
    if (d.last < trafficLast) { traffic = []; trafficLast = 0; return; }
    traffic = traffic.concat(d.rows).slice(-400);
    trafficLast = d.last;
    drawTraffic();
  } catch (err) {
    $("traffic").replaceChildren(el("li", "empty", err.message));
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

// ---------- start ----------
setInterval(() => {
  if (document.hidden) return;
  if (tab === "mail") loadMail();
  if (tab === "stations") loadStations();
  if (tab === "traffic") trafficTick();
}, POLL_MS);

try {
  chat.active = localStorage.getItem("wcr-conv") || chat.active;
  $("conv-title").textContent = chat.active;
} catch (_) { /* private mode */ }
drawRemove();
drawAttach();
connect();
loadStations();
loadEnc();
let first = "chat";
try { first = localStorage.getItem("wcr-tab") || "chat"; } catch (_) { /* private mode */ }
if (!TABS.includes(first)) first = "chat";
showTab(first);
// The station page's Reply opens /app#dm=CALL: a separate direct chat.
let dmHash = "";
try { dmHash = decodeURIComponent(location.hash); } catch (_) { /* bad escape */ }
const dm = /^#dm=([A-Za-z0-9/]+)$/.exec(dmHash);
if (dm) {
  history.replaceState(null, "", "/app");
  openDm(dm[1]);
}
