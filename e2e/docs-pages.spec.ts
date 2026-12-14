import { expect, test, type Page } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

// Every docs and guides page: loads cleanly, fits a phone, its live diagrams finish
// in reduced motion, and every internal link resolves.
const PAGES = [
  "/docs.html",
  "/docs/api.html",
  "/docs/band-plan.html",
  "/docs/apps.html",
  "/docs/bridging.html",
  "/docs/calling.html",
  "/docs/compare.html",
  "/docs/deploy.html",
  "/docs/email.html",
  "/docs/encryption.html",
  "/docs/hops.html",
  "/docs/mixed-band.html",
  "/docs/modes.html",
  "/docs/protocol.html",
  "/docs/scenarios.html",
  "/docs/store-forward.html",
  "/guides/try.html",
  "/guides/install.html",
  "/docs/marks.html",
  "/docs/weak.html",
  "/guides/antennas-hf.html",
  "/guides/antennas-vhf.html",
  "/guides/handheld.html",
  "/guides/hf.html",
  "/guides/pi.html",
  "/guides/radio.html",
  "/guides/radios.html",
  "/guides/start.html",
  "/guides/troubleshooting.html",
  "/guides/vox.html",
  "/guides/vr-n76.html",
  "/guides/weechat.html",
];

for (const path of PAGES) {
  test(`${path} loads cleanly and fits a phone`, async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: 375, height: 812 }, reducedMotion: "reduce" });
    const page = await ctx.newPage();
    const errors: string[] = [];
    page.on("pageerror", (e) => errors.push(e.message));
    page.on("console", (m) => {
      if (m.type() === "error") errors.push(m.text());
    });
    await page.goto(path);
    await expect(page.locator("main h1")).toBeVisible();

    // The page scrolls inside .page-wrap; only diagrams and code may scroll sideways, in their own box.
    const overflow = await page.evaluate(() => {
      const wrap = document.querySelector(".page-wrap") ?? document.documentElement;
      return wrap.scrollWidth - wrap.clientWidth;
    });
    expect(overflow, "sideways scroll at phone width").toBeLessThanOrEqual(1);

    // Live diagrams: valid step data, and the finished state has a status line.
    const live = page.locator("[data-live-dgm]");
    for (let i = 0; i < (await live.count()); i++) {
      const fig = live.nth(i);
      await expect(fig.locator("[data-live-status]")).not.toBeEmpty();
      await expect(fig.locator("svg .seg.is-live")).toHaveCount(0);
      const fits = await fig.locator(".dgm-wrap").first().evaluate((el) => el.scrollWidth <= el.clientWidth + 1);
      expect(fits, "live diagram fits a phone").toBe(true);
    }

    expect(errors).toEqual([]);
    await ctx.close();
  });
}

test("internal links on docs and guides pages resolve", async ({ page, request }) => {
  const seen = new Set<string>();
  const broken: string[] = [];
  for (const path of PAGES) {
    await page.goto(path);
    const hrefs = await page.$$eval("main a[href]", (as) => as.map((a) => a.getAttribute("href") ?? ""));
    for (const href of hrefs) {
      if (!href.startsWith("/") || href.startsWith("//")) continue;
      const [url, hash] = href.split("#");
      const key = url || path;
      if (!seen.has(key)) {
        seen.add(key);
        const res = await request.get(key);
        if (!res.ok()) broken.push(`${path} → ${href} (${res.status()})`);
      }
      if (hash) {
        await page.goto(key);
        const found = await page.locator(`[id="${hash}"], a[name="${hash}"]`).count();
        if (!found) broken.push(`${path} → ${href} (no #${hash})`);
        await page.goto(path);
      }
    }
  }
  expect(broken).toEqual([]);
});

// #171: the one docs page (guides and reference) and the shared article list (web/articles.js).
type Article = { href: string; cat: string; title: string; desc: string; keywords: string };
type Category = { id: string; group: string; title: string };
async function articleList(page: Page) {
  return page.evaluate(() => {
    const w = window as unknown as { WCR: { articles: { ARTICLES: Article[]; CATEGORIES: Category[] } } };
    return w.WCR.articles;
  });
}
const WEB = path.join(__dirname, "..", "web");
// Redirect stubs left at old URLs are not articles.
const isStub = (file: string) => fs.readFileSync(file, "utf8").includes('http-equiv="refresh"');
const FILES = ["guides", "docs"].flatMap((dir) =>
  fs
    .readdirSync(path.join(WEB, dir))
    .filter((f) => f.endsWith(".html") && !isStub(path.join(WEB, dir, f)))
    .map((f) => "/" + dir + "/" + f)
);
// Site pages that also have a home category (#176).
const HOMED = [...FILES, "/why.html"];

test("every guide and doc has exactly one home category on the docs page", async ({ page }) => {
  await page.goto("/docs.html");
  const sections = page.locator("section[data-cat]");
  for (let i = 0; i < (await sections.count()); i++) {
    const cards = sections.nth(i).locator("a.guide-card");
    expect(await cards.count(), "no category over 7 cards").toBeLessThanOrEqual(7);
  }
  const homes = await page.$$eval("section[data-cat] a.guide-card", (as) => as.map((a) => a.getAttribute("href") ?? ""));
  // Only the Start here row repeats, at most 3 cards, all marked featured.
  const start = page.locator(".index-start a.guide-card");
  expect(await start.count()).toBeLessThanOrEqual(3);
  expect(await page.locator(".index-start a.guide-card:not(.featured)").count()).toBe(0);
  expect([...homes].sort()).toEqual([...HOMED].sort());
  // Two groups: Guides first, then Reference.
  expect(await page.$$eval("section.doc-group", (gs) => gs.map((g) => g.id))).toEqual(["guides", "reference"]);
});

test("the docs cards, page titles and h1s match the shared article list", async ({ page }) => {
  await page.goto("/docs.html");
  const { ARTICLES, CATEGORIES } = await articleList(page);
  expect(ARTICLES.map((a) => a.href).sort()).toEqual([...HOMED].sort());
  for (const c of CATEGORIES) {
    const want = ARTICLES.filter((a) => a.cat === c.id);
    const cards = page.locator('section[data-cat="' + c.id + '"] a.guide-card');
    await expect(cards.locator("h2")).toHaveText(want.map((a) => a.title));
    await expect(cards.locator("p")).toHaveText(want.map((a) => a.desc));
    await expect(page.locator('.jump-bar a[href="#' + c.id + '"]')).toHaveText(c.title);
  }
  for (const a of ARTICLES) {
    expect(a.desc.length, a.href + " description").toBeLessThanOrEqual(90);
    const html = fs.readFileSync(path.join(WEB, a.href), "utf8");
    const title = html.match(/<title>(.*?) \| WeeChat Radio<\/title>/)?.[1] ?? "";
    expect(title.replace(/&amp;/g, "&"), a.href + " <title>").toBe(a.title);
    await page.goto(a.href);
    const h1 = (await page.locator("h1").first().textContent())!.replace("weechat-radio:$", "").trim();
    expect(h1, a.href + " h1").toBe(a.title);
  }
});

test("article pages show the breadcrumb and next / previous from the shared list", async ({ page }) => {
  await page.goto("/guides/antennas-hf.html");
  await expect(page.locator(".crumb")).toHaveText("docs › Guides › Antennas and planning › HF antennas");
  await expect(page.locator(".crumb a").nth(2)).toHaveAttribute("href", "/docs.html#plan-a-contact");
  await expect(page.locator(".article-next")).toHaveText(/Next in Antennas and planning: VHF and UHF antennas\s→/);
  await page.locator(".article-next a").click();
  await expect(page).toHaveURL(/antennas-vhf(\.html)?$/);
  await expect(page.locator(".article-next")).toHaveText(/← Previous: HF antennas/);
  await page.goto("/why.html");
  await expect(page.locator(".crumb")).toHaveText("docs › Reference › Why, and how it compares › Why WeeChat Radio");
  await expect(page.locator(".article-next")).toHaveText(/Next in Why, and how it compares: Compare modes\s→/);
});

test("the filter searches guides and reference together, and Escape clears it", async ({ page }) => {
  await page.goto("/docs.html");
  const input = page.getByLabel("Filter guides and reference");
  await input.fill("antenna");
  const shown = page.locator("section[data-cat] a.guide-card:not([hidden])");
  await expect(shown.locator("h2")).toHaveText(["HF antennas", "VHF and UHF antennas"]);
  await expect(page.locator(".index-filter-status")).toHaveText("2 matches in guides and reference.");
  await input.fill("winlink");
  await expect(shown.locator("h2")).toHaveText(["Compare apps"]);
  await input.fill("why");
  await expect(shown.locator("h2")).toHaveText(["Why WeeChat Radio"]);
  await input.fill("zzzz");
  await expect(page.locator(".index-empty")).toBeVisible();
  await input.press("Escape");
  await expect(input).toHaveValue("");
  await expect(page.locator(".index-empty")).toBeHidden();
  await expect(page.locator(".index-start")).toBeVisible();
  expect(await shown.count()).toBe(await page.locator("section[data-cat] a.guide-card").count());
});

test("a jump chip marks its own category, even a short one near the bottom", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/docs.html");
  const chip = page.locator('.jump-bar a[href="#plan-a-contact"]');
  await chip.click();
  await expect(chip).toHaveAttribute("aria-current", "true");
  await expect(page.locator(".jump-bar a[aria-current]")).toHaveCount(1);
});

test("the antennas sit in Antennas and planning, with featured cards (#177)", async ({ page }) => {
  await page.goto("/docs.html");
  await expect(page.locator('#plan-a-contact a[href="/guides/antennas-hf.html"].featured')).toHaveCount(1);
  await expect(page.locator('#plan-a-contact a[href="/guides/antennas-vhf.html"].featured')).toHaveCount(1);
  await page.locator('.jump-bar a[href="#plan-a-contact"]').click();
  await expect(page.locator('#plan-a-contact a[href="/guides/antennas-hf.html"]')).toBeInViewport();
  await expect(page.locator('#plan-a-contact a[href="/guides/antennas-vhf.html"]')).toBeInViewport();
});

test("an old guides anchor lands on the matching category", async ({ page }) => {
  await page.goto("/guides.html#antennas");
  await expect(page).toHaveURL(/\/docs\.html#plan-a-contact$/);
});

test("the radio articles point on to the antenna guides (#177)", async ({ page }) => {
  for (const [slug, first] of [
    ["radio", "hf"], ["hf", "hf"], ["radios", "hf"], ["handheld", "vhf"], ["vox", "vhf"], ["vr-n76", "vhf"],
  ]) {
    await page.goto("/guides/" + slug + ".html");
    const links = page.locator(".next-antenna a");
    await expect(links, slug).toHaveCount(2);
    await expect(links.first(), slug).toHaveAttribute("href", "/guides/antennas-" + first + ".html");
  }
});

test("the skip link is the first Tab stop on the docs page", async ({ page }) => {
  await page.goto("/docs.html");
  await page.keyboard.press("Tab");
  await expect(page.locator(":focus")).toHaveText("Skip to docs");
});

for (const width of [390, 360]) {
  test("the docs page fits a " + width + " px phone: no sideways scroll, a sticky jump bar", async ({ page }) => {
    await page.setViewportSize({ width, height: 844 });
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto("/docs.html");
    await expect(page.locator(".index-filter")).toBeVisible();
    const size = await page.evaluate(() => ({
      sideways: document.documentElement.scrollWidth - document.documentElement.clientWidth,
    }));
    expect(size.sideways, "sideways scroll").toBeLessThanOrEqual(0);
    const cut = await page.$$eval(".section-lead", (ps) => ps.filter((p) => p.scrollWidth > p.clientWidth).map((p) => p.textContent));
    expect(cut, "section intro lines wrap, not cut").toEqual([]);
    const rows = await page.$$eval("section[data-cat] a.guide-card", (as) => as.map((a) => a.getBoundingClientRect().height));
    expect(Math.max(...rows), "row height").toBeLessThanOrEqual(72);
    // A jump chip goes to its section and the bar stays under the top bar.
    const last = page.locator(".jump-bar a").last();
    await last.click();
    await expect(last).toHaveAttribute("aria-current", "true");
    const bar = await page.locator(".jump-bar").boundingBox();
    const top = await page.locator(".topbar").boundingBox();
    expect(Math.abs(bar!.y - (top!.y + top!.height))).toBeLessThanOrEqual(2);
  });
}

// #186: the cards on screen match the "N matches" count; a matching
// section doesn't keep its non-matching cards visible.
for (const word of ["vox", "windows", "why", "winlink"]) {
  test('filtering the docs page for "' + word + '" shows only the matching cards', async ({ page }) => {
    await page.goto("/docs.html");
    await page.getByLabel("Filter guides and reference").fill(word);
    const shown = await page.locator("section[data-cat] a.guide-card:visible").count();
    expect(shown).toBeGreaterThanOrEqual(1);
    const word2 = shown === 1 ? "1 match" : shown + " matches";
    await expect(page.locator(".index-filter-status")).toHaveText(new RegExp("^" + word2 + " "));
    // Every card still on screen matches the word.
    const texts = await page.locator("section[data-cat] a.guide-card:visible").evaluateAll(
      (els, w) => els.filter((e) => !((e.textContent || "") + " " + (e.getAttribute("data-keywords") || "")).toLowerCase().includes(w)).length, word);
    expect(texts).toBe(0);
  });
}
