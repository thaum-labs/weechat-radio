/* SPDX-License-Identifier: Apache-2.0 */
// Every guide and doc, plus the Why page, in one list (#171, #176). Each article has one home
// category, and each category sits in one of two groups on the one docs page
// (docs.html): Guides (do something, step by step) and Reference (look
// something up, or understand why it works that way). The docs page carries
// the same cards as static HTML (an e2e test keeps them in step); this list
// drives the filter, the breadcrumb and the next / previous links at the
// foot of each article.
(function (global) {
  const GROUPS = [
    { id: "guides", title: "Guides" },
    { id: "reference", title: "Reference" },
  ];

  const CATEGORIES = [
    { id: "get-started", group: "guides", title: "Get started" },
    { id: "install", group: "guides", title: "Other ways to run it" },
    { id: "connect-a-radio", group: "guides", title: "Connect a radio" },
    { id: "plan-a-contact", group: "guides", title: "Antennas and planning" },
    { id: "how-it-works", group: "reference", title: "How it works" },
    { id: "features", group: "reference", title: "Features" },
    { id: "signals", group: "reference", title: "Signals and presets" },
    { id: "frequencies", group: "reference", title: "Frequencies" },
    { id: "compared", group: "reference", title: "Why, and how it compares" },
    { id: "developers", group: "reference", title: "For developers and hub operators" },
  ];

  const ARTICLES = [
    // guides: Get started
    { href: "/guides/start.html", cat: "get-started", title: "5-minute start", desc: "Install, pick a name, send a test chat. No radio needed.", keywords: "begin first install quick" },
    { href: "/guides/try.html", cat: "get-started", title: "Try it with two computers", desc: "No radio, or two cheap walkie-talkies. Hear a message travel as sound.", keywords: "speaker microphone test demo new" },
    { href: "/guides/install.html", cat: "get-started", title: "Install on your computer", desc: "Windows, macOS or Linux: one install line, then setup, the window, the background service and updates.", keywords: "install windows pc powershell macos mac apple homebrew linux ubuntu debian usb permission service update path" },
    { href: "/guides/troubleshooting.html", cat: "get-started", title: "Troubleshooting", desc: "Administrator PowerShell, a slow install, a window that will not open, and a PC clock that is off.", keywords: "help error problem stuck fix clock" },
    // guides: Other ways to run it
    { href: "/guides/pi.html", cat: "install", title: "Raspberry Pi gateway", desc: "An always-on gateway on a Pi and a Digirig: email and the internet for Radio+ stations.", keywords: "raspberry pi gateway digirig headless server web browser always-on" },
    { href: "/guides/weechat.html", cat: "install", title: "WeeChat", desc: "Use the WeeChat program instead of the built-in window.", keywords: "irc client terminal" },
    // guides: Connect a radio
    { href: "/guides/radio.html", cat: "connect-a-radio", title: "Pick a radio path", desc: "Four setups. Choose the picture that matches your station.", keywords: "radio setup chooser cable" },
    { href: "/guides/radios.html", cat: "connect-a-radio", title: "Supported radios", desc: "Pick your radio by name: X6100, G90, FT-710, QDX and more.", keywords: "xiegu yaesu icom kenwood qrp rig list" },
    { href: "/guides/vr-n76.html", cat: "connect-a-radio", title: "VR-N76 / UV-PRO over Bluetooth", desc: "Radios with a built-in TNC. No cable at all.", keywords: "bluetooth tnc btech vero handheld" },
    { href: "/guides/handheld.html", cat: "connect-a-radio", title: "Handheld + Digirig", desc: "A walkie-talkie and a USB sound cable.", keywords: "digirig usb baofeng ht walkie-talkie" },
    { href: "/guides/vox.html", cat: "connect-a-radio", title: "Any radio with VOX", desc: "A headphone cable. The radio keys when it hears tones.", keywords: "vox cable audio speaker mic" },
    { href: "/guides/hf.html", cat: "connect-a-radio", title: "HF rig with CAT", desc: "A big HF radio the computer can control over USB.", keywords: "cat rig control usb hf transceiver" },
    // guides: Antennas and planning
    { href: "/guides/antennas-hf.html", cat: "plan-a-contact", title: "HF antennas", desc: "Dipole, end-fed, vertical, loop or beam: how long, how high, which bands.", keywords: "antenna dipole end-fed efhw vertical loop beam mp1 loft calculator" },
    { href: "/guides/antennas-vhf.html", cat: "plan-a-contact", title: "VHF and UHF antennas", desc: "From the handheld whip to a collinear on the roof: sizes and range.", keywords: "antenna whip collinear yagi 2m 70cm calculator" },
    { href: "/guides/range.html", cat: "plan-a-contact", title: "Range test map", desc: "Drive with /rangetest on, drop the log, see where you had signal.", keywords: "range test coverage survey drive gps signal snr map rangetest" },
    { href: "/guides/band.html", cat: "plan-a-contact", title: "Path planner", desc: "Drop two pins. Get a calling frequency, USB or FM, and a power.", keywords: "plan which frequency band path map propagation" },
    // reference: How it works
    { href: "/docs/scenarios.html", cat: "how-it-works", title: "Common setups", desc: "Five everyday setups, animated, from a walkie-talkie to email over radio.", keywords: "scenarios examples gateway animated" },
    { href: "/docs/modes.html", cat: "how-it-works", title: "Modes", desc: "What each mode is for: internet, radio, radio-plus and the rest.", keywords: "internet radio radio-plus gateway map telemetry tower" },
    { href: "/docs/bridging.html", cat: "how-it-works", title: "Cross-frequency chat", desc: "Same dial on RF. Different bands via a gateway and the hub, and what a gateway puts on the air.", keywords: "bridging gateway hub band rf_egress third_party" },
    { href: "/docs/mixed-band.html", cat: "how-it-works", title: "One group: PMR, CB, 2m, and internet", desc: "How PMR446, CB, 2m and a laptop share one channel through the hub.", keywords: "mixed band pmr446 cb 2m group hub" },
    { href: "/docs/hops.html", cat: "how-it-works", title: "Hops", desc: "One dial, a group that is not all in range: stations relay for each other.", keywords: "relay repeat range mesh" },
    { href: "/docs/store-forward.html", cat: "how-it-works", title: "Store and forward", desc: "Where a message waits when the other station is not there yet, and for how long.", keywords: "store-and-forward store forward offline queue outbox waiting held retry relay receipt ack delivery later missed asleep" },
    // reference: Features
    { href: "/docs/email.html", cat: "features", title: "Email", desc: "Internet mail beside Live Chat. Radio-plus goes through a gateway.", keywords: "mail inbox gateway radio-plus auto mail-gw finding" },
    { href: "/docs/encryption.html", cat: "features", title: "Encryption", desc: "Optional, for direct chats and email. Keys swap over the air by themselves.", keywords: "encryption encrypt padlock private key swap sealed secure licence" },
    { href: "/docs/marks.html", cat: "features", title: "Marks and chat commands", desc: "What [tx], [ok] and the other marks mean, plus /report, /file and /wx.", keywords: "marks tx ok rl gw no all delivery receipt report file wx weather commands snr" },
    // reference: Signals and presets
    { href: "/docs/weak.html", cat: "signals", title: "Weak signals", desc: "Presets, retries, the busy channel, and what TX / RETRY mean on the bar.", keywords: "faint fading retry preset snr busy channel csma air queue rf knobs beacon speed" },
    { href: "/docs/vhf-fast.html", cat: "signals", title: "vhf-fast", desc: "The fastest VHF/UHF preset: speed, signal needed, and how to connect the radio.", keywords: "vhf-fast qam16 ofdm preset snr digirig vox bluetooth" },
    // reference: Frequencies
    { href: "/docs/calling.html", cat: "frequencies", title: "Calling frequencies", desc: "Suggested VHF and HF spots. Check your band plan first.", keywords: "frequency spot dial meet" },
    { href: "/docs/band-plan.html", cat: "frequencies", title: "Band plan", desc: "Every band from 160m to 23cm, plus CB and PMR446, to scale.", keywords: "bands frequency allocation iaru cb pmr446" },
    // reference: Why, and how it compares
    { href: "/why.html", cat: "compared", title: "Why WeeChat Radio", desc: "An easier radio app, chat with no radio, and hops between stations.", keywords: "about reasons" },
    { href: "/docs/compare.html", cat: "compared", title: "Compare modes", desc: "WeeChat Radio HF vs JS8, FT8, Olivia, PSK31, APRS. Sortable scores.", keywords: "js8 ft8 olivia psk31 aprs digital modes" },
    { href: "/docs/apps.html", cat: "compared", title: "Compare apps", desc: "WeeChat Radio vs Winlink, JS8Call, VarAC, Fldigi, Meshtastic and more.", keywords: "winlink pat js8call varac fldigi freedata meshtastic" },
    { href: "/docs/vara.html", cat: "compared", title: "Compared with VARA", desc: "How WeeChat Radio compares with VARA (FM and HF) and VarAC, for people already on VARA.", keywords: "vara varac fm hf chat modem" },
    // reference: For developers and hub operators
    { href: "/docs/protocol.html", cat: "developers", title: "Wire protocol", desc: "What a message looks like on radio and on the internet.", keywords: "frame format packet bytes" },
    { href: "/docs/api.html", cat: "developers", title: "Public API", desc: "Live map data. No key to read. Writes are signed.", keywords: "api rest json openapi map data" },
    { href: "/docs/deploy.html", cat: "developers", title: "Deploy the hub", desc: "For people running the public server. Most users skip this.", keywords: "server hub self-host docker caddy" },
  ];

  // Old anchors from before guides and docs became one page.
  const ANCHOR_ALIASES = { antennas: "plan-a-contact", "signals-and-modes": "signals" };

  const byCat = (id) => ARTICLES.filter((a) => a.cat === id);
  const category = (id) => CATEGORIES.find((c) => c.id === id);
  const group = (id) => GROUPS.find((g) => g.id === id);
  const escapeHtml = (s) =>
    String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

  global.WCR = global.WCR || {};
  global.WCR.articles = { GROUPS, CATEGORIES, ARTICLES, byCat, category, group };

  // Article page: "docs › Guides › Antennas › HF antennas" on top and
  // "← Previous" / "Next in Antennas →" at the foot, from the list above.
  function articleNav() {
    const here = location.pathname.replace(/\/$/, "");
    const art = ARTICLES.find((a) => a.href === here || a.href === `${here}.html`);
    const main = document.querySelector("main");
    if (!art || !main) return;
    const cat = category(art.cat);
    const grp = group(cat.group);
    const crumb = main.querySelector(".crumb");
    if (crumb) {
      crumb.innerHTML = `<a href="/docs.html">docs</a> › <a href="/docs.html#${grp.id}">${escapeHtml(grp.title)}</a> › <a href="/docs.html#${cat.id}">${escapeHtml(cat.title)}</a> › <span aria-current="page">${escapeHtml(art.title)}</span>`;
      crumb.setAttribute("aria-label", "Breadcrumb");
    }
    const list = byCat(art.cat);
    const i = list.indexOf(art);
    const prev = list[i - 1];
    const next = list[i + 1];
    if (!prev && !next) return;
    const nav = document.createElement("nav");
    nav.className = "article-next";
    nav.setAttribute("aria-label", `More in ${cat.title}`);
    nav.innerHTML = `${prev ? `<a class="article-prev" href="${prev.href}">← Previous: ${escapeHtml(prev.title)}</a>` : "<span></span>"}${
      next ? `<a class="article-nextlink" href="${next.href}">Next in ${escapeHtml(cat.title)}: ${escapeHtml(next.title)}&nbsp;→</a>` : ""
    }`;
    main.appendChild(nav);
  }

  // Docs page: jump bar highlight, and one filter over every card.
  function indexPage() {
    const page = document.querySelector("main[data-index]");
    if (!page) return;
    const jump = page.querySelector(".jump-bar");
    const sections = [...page.querySelectorAll("section[data-cat]")];
    const groups = [...page.querySelectorAll("section.doc-group")];

    // An old link such as /guides.html#antennas lands on the new category.
    const alias = ANCHOR_ALIASES[location.hash.slice(1)];
    if (alias) {
      history.replaceState(null, "", `#${alias}`);
      const target = document.getElementById(alias);
      if (target) requestAnimationFrame(() => target.scrollIntoView());
    }

    // The current category: the last one whose heading is above 40% of the
    // screen, or the last one once the page is scrolled to the bottom (a
    // short last section never reaches the top).
    if (jump) {
      const links = new Map([...jump.querySelectorAll("a")].map((a) => [a.getAttribute("href").slice(1), a]));
      const scroller = document.querySelector(".page-wrap");
      const atBottom = () =>
        [document.scrollingElement, scroller].every((el) => !el || el.scrollTop + el.clientHeight >= el.scrollHeight - 2) &&
        (window.scrollY > 0 || (scroller && scroller.scrollTop > 0));
      let queued = false;
      // A clicked chip stays current until the reader scrolls by hand.
      let picked = null;
      jump.addEventListener("click", (e) => {
        const a = e.target.closest("a");
        if (a) picked = document.getElementById(a.getAttribute("href").slice(1));
      });
      for (const ev of ["wheel", "touchstart", "keydown"]) addEventListener(ev, () => (picked = null), { passive: true });
      const update = () => {
        queued = false;
        const shown = sections.filter((s) => !s.hidden);
        let current = shown.filter((s) => s.getBoundingClientRect().top < innerHeight * 0.4).pop();
        if (atBottom() && shown.length) current = shown[shown.length - 1];
        if (picked && !picked.hidden) current = picked;
        links.forEach((a, id) => {
          if (current && id === current.id) a.setAttribute("aria-current", "true");
          else a.removeAttribute("aria-current");
        });
      };
      jump.addEventListener("click", () => requestAnimationFrame(update));
      const onScroll = () => {
        if (!queued) requestAnimationFrame(update);
        queued = true;
      };
      addEventListener("scroll", onScroll, { passive: true });
      if (scroller) scroller.addEventListener("scroll", onScroll, { passive: true });
      update();
    }

    const box = page.querySelector(".index-filter");
    const input = box && box.querySelector("input");
    if (!input) return;
    box.hidden = false;
    const status = box.querySelector(".index-filter-status");
    const empty = page.querySelector(".index-empty");
    const cards = [...page.querySelectorAll("a.guide-card")];
    const hide = [page.querySelector(".index-choose"), page.querySelector(".index-start"), page.querySelector(".index-also")];
    const words = (q) => q.toLowerCase().split(/\s+/).filter(Boolean);
    const matches = (text, q) => words(q).every((w) => text.toLowerCase().includes(w));
    const cardText = (a) =>
      `${a.querySelector("h2").textContent} ${a.querySelector("p").textContent} ${a.getAttribute("data-keywords") || ""}`;

    function run() {
      const q = input.value.trim();
      let shown = 0;
      for (const a of cards) {
        const ok = !q || matches(cardText(a), q);
        a.hidden = !ok;
        if (ok && !a.closest(".index-start")) shown++;
      }
      for (const s of sections) s.hidden = !!q && !s.querySelector("a.guide-card:not([hidden])");
      for (const g of groups) g.hidden = !!q && !g.querySelector("section[data-cat]:not([hidden])");
      hide.forEach((el) => el && (el.hidden = !!q));
      empty.hidden = !q || shown > 0;
      status.textContent = q ? `${shown} ${shown === 1 ? "match" : "matches"} in guides and reference.` : "";
    }
    input.addEventListener("input", run);
    input.addEventListener("keydown", (e) => {
      if (e.key !== "Escape") return;
      input.value = "";
      run();
    });
    empty.querySelector("button").addEventListener("click", () => {
      input.value = "";
      run();
      input.focus();
    });
    run();
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", () => {
      articleNav();
      indexPage();
    });
  } else {
    articleNav();
    indexPage();
  }
})(window);
