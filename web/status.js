/* SPDX-License-Identifier: Apache-2.0 */
// Hub status page. Everything here is read from the public hub API with
// plain GETs (CORS is open); nothing is stored and no library is loaded.
//   /healthz            up or down, and how long the answer took
//   /version            release and commit of the running hub
//   /api/v1/stats       stations connected now, lines relayed, uptime
//   /api/v1/nodes?since position samples per station, kept 7 days -> stations reporting per half hour
//   /api/v1/events      tx / rx / relay events, kept 7 days -> events per half hour
// The hub keeps no uptime history, so the check graph is built from this
// visit's own polls and starts empty on every load.
(function () {
  const API = window.WCR.API;
  const POLL_MS = 15000;
  const HISTORY_MS = 5 * 60 * 1000;
  const BUCKET_S = 1800;
  const BUCKETS = 48;
  const KEEP = 60;
  const $ = (id) => document.getElementById(id);
  const pad = (n) => String(n).padStart(2, "0");
  const utcHm = (t) => { const d = new Date(t * 1000); return `${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}`; };
  const utcHms = (d) => `${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}:${pad(d.getUTCSeconds())}`;
  const utcDate = (d) => `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())} ${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())} UTC`;
  const num = (n) => (n == null ? "—" : Number(n).toLocaleString("en-GB"));
  const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));

  function span(secs) {
    if (secs == null) return "—";
    const d = Math.floor(secs / 86400), h = Math.floor((secs % 86400) / 3600), m = Math.floor((secs % 3600) / 60);
    if (d) return `${d} d ${h} h`;
    if (h) return `${h} h ${m} min`;
    return `${m} min`;
  }

  async function get(path, ms) {
    const ctl = new AbortController();
    const t = setTimeout(() => ctl.abort(), ms || 8000);
    try {
      const res = await fetch(API + path, { signal: ctl.signal, cache: "no-store" });
      if (!res.ok) throw new Error("HTTP " + res.status);
      return res;
    } finally {
      clearTimeout(t);
    }
  }

  // ---- live checks ------------------------------------------------------
  const checks = []; // { t: Date, ms: number | null }
  let state = "checking";

  function setState(next, detail) {
    state = next;
    const hero = $("st-hero");
    hero.dataset.state = next;
    $("st-state").textContent = { operational: "Operational", degraded: "Degraded", down: "Hub unreachable", checking: "Checking…" }[next];
    $("st-detail").textContent = detail || "";
  }

  async function check() {
    const t0 = performance.now();
    let ms = null, stats = null, version = null, err = "";
    try {
      const z = await (await get("/healthz", 6000)).text();
      ms = Math.round(performance.now() - t0);
      if (z.trim() !== "ok") err = "health check said “" + z.trim().slice(0, 20) + "”";
    } catch (e) {
      err = e.name === "AbortError" ? "no answer in 6 s" : String(e.message || e);
    }
    if (ms !== null) {
      const [s, v] = await Promise.allSettled([get("/api/v1/stats", 6000).then((r) => r.json()), get("/version", 6000).then((r) => r.json())]);
      stats = s.status === "fulfilled" ? s.value : null;
      version = v.status === "fulfilled" ? v.value : null;
    }
    const now = new Date();
    checks.push({ t: now, ms: err ? null : ms });
    if (checks.length > KEEP) checks.shift();

    if (err) {
      setState("down", `${err}. Last check ${utcHms(now)} UTC.`);
    } else if (!stats) {
      setState("degraded", `Health check ok (${ms} ms), but the stats API did not answer. ${utcHms(now)} UTC.`);
    } else if (ms > 2000) {
      setState("degraded", `Answering slowly: ${ms} ms. ${utcHms(now)} UTC.`);
    } else {
      setState("operational", `Health check ok in ${ms} ms. ${utcHms(now)} UTC.`);
    }
    if (stats) {
      $("k-online").textContent = num(stats.nodes_online);
      $("k-fwd").textContent = num(stats.forwarded);
      $("k-up").textContent = span(stats.uptime_secs);
      $("k-since").textContent = stats.uptime_secs == null ? "" : "since " + utcDate(new Date(Date.now() - stats.uptime_secs * 1000));
    }
    if (version) $("k-ver").textContent = `v${version.version}${version.commit ? " · " + version.commit.slice(0, 7) : ""}`;
    drawChecks();
  }

  // ---- 24 hour history, from what the hub already keeps ----------------
  let hist = null; // { stations: number[], events: number[], capped: boolean, total: number, startB: number }

  async function loadHistory() {
    const nowS = Math.floor(Date.now() / 1000);
    const curB = Math.floor(nowS / BUCKET_S);
    const startB = curB - (BUCKETS - 1);
    const since = startB * BUCKET_S;
    const LIMIT = 5000;
    const [tr, ev] = await Promise.allSettled([
      get("/api/v1/nodes?since=" + since, 20000).then((r) => r.json()),
      get("/api/v1/events?since=" + since + "&limit=" + LIMIT, 20000).then((r) => r.json()),
    ]);
    const sets = Array.from({ length: BUCKETS }, () => new Set());
    const events = new Array(BUCKETS).fill(0);
    let calls = new Set(), nEvents = 0;
    if (tr.status === "fulfilled") {
      for (const row of tr.value.trail || []) {
        const i = Math.floor(row.ts / BUCKET_S) - startB;
        if (i >= 0 && i < BUCKETS) { sets[i].add(row.callsign); calls.add(row.callsign); }
      }
    }
    let capped = false;
    if (ev.status === "fulfilled") {
      const list = ev.value.events || [];
      capped = list.length >= LIMIT;
      for (const e of list) {
        const i = Math.floor(e.ts / BUCKET_S) - startB;
        if (i >= 0 && i < BUCKETS) { events[i]++; nEvents++; }
      }
    }
    hist = {
      startB,
      stations: sets.map((s) => s.size),
      events,
      capped,
      calls: calls.size,
      nEvents,
      okStations: tr.status === "fulfilled",
      okEvents: ev.status === "fulfilled",
    };
    $("k-heard").textContent = hist.okStations ? num(hist.calls) : "—";
    drawHistory();
  }

  // ---- drawing ----------------------------------------------------------
  const W = 760, PL = 36, PR = 8;
  function niceMax(v) {
    if (v <= 4) return 4;
    const p = Math.pow(10, Math.floor(Math.log10(v)));
    for (const m of [1, 2, 5, 10]) if (v <= m * p) return m * p;
    return v;
  }

  function drawHistory() {
    const box = $("hist-chart");
    if (!hist) return;
    if (!hist.okStations) {
      box.innerHTML = '<p class="st-empty">The 24 hour history could not be loaded. The live checks above still work.</p>';
      return;
    }
    const n = BUCKETS, plotW = W - PL - PR, step = plotW / n;
    const sTop = 10, sH = 120, eTop = 150, eH = 48, axisY = 218;
    const sMax = niceMax(Math.max.apply(null, hist.stations));
    const eMax = niceMax(Math.max.apply(null, hist.events));
    const x = (i) => PL + i * step;
    const sy = (v) => sTop + sH - (v / sMax) * sH;
    let g = "";
    // grid and y labels
    for (const f of [0, 0.5, 1]) {
      const y = sTop + sH - f * sH;
      g += `<line class="st-grid" x1="${PL}" x2="${W - PR}" y1="${y}" y2="${y}"/><text class="st-ylab" x="${PL - 6}" y="${y + 3}" text-anchor="end">${Math.round(f * sMax)}</text>`;
    }
    // stations as steps + area
    let d = "";
    hist.stations.forEach((v, i) => { d += (i ? "L" : "M") + x(i).toFixed(1) + " " + sy(v).toFixed(1) + "L" + x(i + 1).toFixed(1) + " " + sy(v).toFixed(1); });
    g += `<path class="st-area" d="${d}L${x(n)} ${sTop + sH}L${PL} ${sTop + sH}Z"/><path class="st-line" d="${d}"/>`;
    // events as bars
    const bw = Math.max(1, step - 2);
    hist.events.forEach((v, i) => {
      if (!v) return;
      const h = Math.max(2, (v / eMax) * eH);
      g += `<rect class="st-bar" x="${(x(i) + 1).toFixed(1)}" y="${(eTop + eH - h).toFixed(1)}" width="${bw.toFixed(1)}" height="${h.toFixed(1)}"/>`;
    });
    g += `<line class="st-grid" x1="${PL}" x2="${W - PR}" y1="${eTop + eH}" y2="${eTop + eH}"/><text class="st-ylab" x="${PL - 6}" y="${eTop + eH + 3}" text-anchor="end">0</text><text class="st-ylab" x="${PL - 6}" y="${eTop + 3}" text-anchor="end">${eMax}</text>`;
    // x axis: every 4 hours, UTC
    for (let i = 0; i <= n; i++) {
      const t = (hist.startB + i) * BUCKET_S;
      const hr = new Date(t * 1000).getUTCHours(), mn = new Date(t * 1000).getUTCMinutes();
      if (mn === 0 && hr % 4 === 0) g += `<line class="st-tick" x1="${x(i)}" x2="${x(i)}" y1="${eTop + eH}" y2="${eTop + eH + 4}"/><text class="st-xlab" x="${x(i)}" y="${axisY}" text-anchor="middle">${pad(hr)}:00</text>`;
    }
    g += `<text class="st-cap" x="${PL}" y="${eTop - 6}">events</text>`;
    // hover columns
    for (let i = 0; i < n; i++) {
      const t0 = (hist.startB + i) * BUCKET_S;
      const tip = `${utcHm(t0)}–${utcHm(t0 + BUCKET_S)} UTC · ${hist.stations[i]} ${hist.stations[i] === 1 ? "station" : "stations"} · ${hist.events[i]} ${hist.events[i] === 1 ? "event" : "events"}`;
      g += `<rect class="st-hit" data-i="${i}" data-tip="${esc(tip)}" x="${x(i)}" y="0" width="${step}" height="${eTop + eH}"/>`;
    }
    const now = hist.stations[n - 1];
    const label = `Stations reporting per half hour over the last 24 hours: ${hist.calls} different stations heard, ${now} in the latest half hour.`;
    box.innerHTML = `<svg class="st-svg" viewBox="0 0 ${W} 230" role="img" aria-label="${esc(label)}" preserveAspectRatio="xMidYMid meet">${g}</svg><div class="st-tip" hidden></div>`;
    $("hist-note").textContent = (hist.okEvents ? "" : "Events could not be loaded. ") + (hist.capped ? "Events are capped at 5,000 for this view. " : "");
    wireTip(box);
  }

  function wireTip(box) {
    const tip = box.querySelector(".st-tip");
    const svg = box.querySelector("svg");
    const show = (hit, ev) => {
      tip.hidden = false;
      tip.textContent = hit.dataset.tip;
      const r = box.getBoundingClientRect();
      let left = ev.clientX - r.left + 12;
      if (left > r.width - 250) left = ev.clientX - r.left - 252;
      tip.style.left = Math.max(0, left) + "px";
      tip.style.top = "6px";
      svg.querySelectorAll(".st-hit.on").forEach((e) => e.classList.remove("on"));
      hit.classList.add("on");
    };
    svg.addEventListener("pointermove", (ev) => { const h = ev.target.closest(".st-hit"); if (h) show(h, ev); });
    svg.addEventListener("pointerleave", () => { tip.hidden = true; svg.querySelectorAll(".st-hit.on").forEach((e) => e.classList.remove("on")); });
  }

  function drawChecks() {
    const box = $("check-chart");
    const okMs = checks.filter((c) => c.ms != null).map((c) => c.ms);
    const H = 110, top = 8, bot = 92, left = 36, right = 8;
    const yMax = niceMax(Math.max(200, Math.max.apply(null, okMs.length ? okMs : [0]) * 1.15));
    const plotW = W - left - right;
    const x = (i) => left + (KEEP > 1 ? (i + (KEEP - checks.length)) * (plotW / (KEEP - 1)) : 0);
    const y = (v) => bot - (v / yMax) * (bot - top);
    let g = "";
    for (const f of [0, 1]) {
      const yy = bot - f * (bot - top);
      g += `<line class="st-grid" x1="${left}" x2="${W - right}" y1="${yy}" y2="${yy}"/><text class="st-ylab" x="${left - 6}" y="${yy + 3}" text-anchor="end">${Math.round(f * yMax)} ms</text>`;
    }
    let path = "", pen = false;
    checks.forEach((c, i) => {
      if (c.ms == null) { pen = false; return; }
      path += (pen ? "L" : "M") + x(i).toFixed(1) + " " + y(c.ms).toFixed(1);
      pen = true;
    });
    if (path) g += `<path class="st-line st-line--ok" d="${path}"/>`;
    checks.forEach((c, i) => {
      if (c.ms == null) g += `<g class="st-fail"><line x1="${x(i)}" x2="${x(i)}" y1="${top}" y2="${bot}"/><circle cx="${x(i)}" cy="${bot}" r="4"/></g>`;
      else g += `<circle class="st-dot" cx="${x(i)}" cy="${y(c.ms).toFixed(1)}" r="2.5"><title>${utcHms(c.t)} UTC · ${c.ms} ms</title></circle>`;
    });
    g += `<text class="st-xlab" x="${left}" y="${H + 6}">${Math.round((KEEP * POLL_MS) / 60000)} min ago</text><text class="st-xlab" x="${W - right}" y="${H + 6}" text-anchor="end">now</text>`;
    const ok = checks.filter((c) => c.ms != null).length;
    const sorted = okMs.slice().sort((a, b) => a - b);
    const med = sorted.length ? sorted[Math.floor(sorted.length / 2)] : null;
    box.innerHTML = `<svg class="st-svg" viewBox="0 0 ${W} 122" role="img" aria-label="Health check round trip for the last ${checks.length} checks: ${ok} ok, ${checks.length - ok} failed">${g}</svg>`;
    $("check-sum").textContent = checks.length
      ? `${ok} of ${checks.length} checks ok${med != null ? " · median " + med + " ms" : ""}`
      : "waiting for the first check";
  }

  // ---- loop ---------------------------------------------------------------
  let lastHist = 0;
  async function tick() {
    if (!document.hidden) {
      await check();
      if (Date.now() - lastHist > HISTORY_MS) { lastHist = Date.now(); loadHistory(); }
    }
    setTimeout(tick, POLL_MS);
  }
  document.addEventListener("visibilitychange", () => { if (!document.hidden && Date.now() - lastHist > HISTORY_MS) { lastHist = Date.now(); loadHistory(); check(); } });
  document.addEventListener("DOMContentLoaded", () => {
    $("api-host").textContent = API.replace(/^https?:\/\//, "");
    drawChecks();
    tick();
  });
})();
