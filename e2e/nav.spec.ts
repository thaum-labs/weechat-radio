import { expect, test } from "@playwright/test";

// #177: one top bar, in one order, on every page. Guides and docs are one
// "docs" item now, and the hub status page is linked from the footer. The markup is copied into
// each page (so it works without JS); this keeps the copies the same.

const NAV = [
  ["about", "/why.html"],
  ["vs VARA", "/docs/vara.html"],
  ["plan", "/guides/band.html"],
  ["map", "/map.html"],
  ["docs", "/docs.html"],
  ["changelog", "/changelog.html"],
  ["github", "https://github.com/thaum-labs/weechat-radio"],
  ["download", "/downloads.html"],
];

// Page, and the item marked as the current page (null on home).
const PAGES: [string, string | null][] = [
  ["/", null],
  ["/why.html", "about"],
  ["/docs/vara.html", "vs VARA"],
  ["/map.html", "map"],
  ["/downloads.html", "download"],
  // The hub status page is linked from the footer, not the top bar.
  ["/status.html", null],
  ["/changelog.html", "changelog"],
  ["/docs.html", "docs"],
  ["/guides/band.html", "plan"],
  ["/docs/api.html", "docs"],
  ["/docs/apps.html", "docs"],
  ["/docs/bridging.html", "docs"],
  ["/docs/compare.html", "docs"],
  ["/docs/deploy.html", "docs"],
  ["/docs/email.html", "docs"],
  ["/docs/hops.html", "docs"],
  ["/docs/mixed-band.html", "docs"],
  ["/docs/modes.html", "docs"],
  ["/docs/protocol.html", "docs"],
  ["/docs/scenarios.html", "docs"],
  ["/docs/store-forward.html", "docs"],
  ["/guides/try.html", "docs"],
  ["/guides/install.html", "docs"],
  ["/docs/marks.html", "docs"],
  ["/docs/weak.html", "docs"],
  ["/docs/calling.html", "docs"],
  ["/docs/band-plan.html", "docs"],
  ["/guides/antennas-hf.html", "docs"],
  ["/guides/antennas-vhf.html", "docs"],
  ["/guides/handheld.html", "docs"],
  ["/guides/hf.html", "docs"],
  ["/guides/pi.html", "docs"],
  ["/guides/radio.html", "docs"],
  ["/guides/radios.html", "docs"],
  ["/guides/range.html", "docs"],
  ["/guides/start.html", "docs"],
  ["/guides/troubleshooting.html", "docs"],
  ["/guides/vox.html", "docs"],
  ["/guides/vr-n76.html", "docs"],
  ["/guides/weechat.html", "docs"],
];

test("every page has the same top bar, with one current item", async ({ page }) => {
  await page.route(/unpkg|arcgisonline|cartocdn|7380|7373|open-meteo|kc2g|github\.com\/repos/, (r) => r.abort());
  for (const [path, current] of PAGES) {
    await page.goto(path);
    const links = page.locator("header.topbar nav a");
    const got = await links.evaluateAll((as) => as.map((a) => [a.textContent!.trim(), a.getAttribute("href")]));
    expect(got, path).toEqual(NAV);
    const marked = await page.locator('header.topbar nav a[aria-current="page"]').allTextContents();
    expect(marked.map((t) => t.trim()), path).toEqual(current ? [current] : []);
    await expect(page.locator("header.topbar nav a.on"), path).toHaveCount(current ? 1 : 0);
  }
});

test("the top bar fits one line at 1280 and download stands out", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  for (const path of ["/", "/map.html", "/guides/band.html", "/guides/antennas-hf.html"]) {
    await page.goto(path);
    const tops = await page.locator("header.topbar nav a").evaluateAll((as) => as.map((a) => Math.round(a.getBoundingClientRect().top + a.getBoundingClientRect().height / 2)));
    expect(Math.max(...tops) - Math.min(...tops), `${path} nav on one line`).toBeLessThanOrEqual(2);
    const scroll = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(scroll, path).toBeLessThanOrEqual(0);
  }
  const cta = page.locator("header.topbar nav a.nav-cta");
  await expect(cta).toHaveCSS("background-color", "rgb(125, 155, 255)");
  await expect(page.getByRole("link", { name: "WeeChat Radio on GitHub" })).toHaveCount(1);
});

for (const path of ["/", "/docs.html"]) {
  test(`the phone menu on ${path} lists the same items, download last`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(path);
    const toggle = page.locator(".nav-toggle");
    await toggle.click();
    const links = page.locator("header.topbar nav a");
    await expect(links.first()).toBeVisible();
    expect(await links.allTextContents().then((t) => t.map((s) => s.trim()))).toEqual(NAV.map(([label]) => label));
    const nav = await page.locator("header.topbar nav").boundingBox();
    const cta = await page.locator("header.topbar nav a.nav-cta").boundingBox();
    expect(cta!.width).toBeGreaterThan(nav!.width - 40);
    await page.keyboard.press("Escape");
    await expect(links.first()).toBeHidden();
  });
}

// #185: the map's top bar also carries node counts; it stays one line on
// narrow desktops too.
test("the map top bar stays one line at 961 to 999 px", async ({ page }) => {
  await page.route(/unpkg|arcgisonline|cartocdn|7380|7373|open-meteo|kc2g|github\.com\/repos/, (r) => r.abort());
  for (const width of [961, 970, 985, 999]) {
    await page.setViewportSize({ width, height: 800 });
    await page.goto("/map.html");
    const h = await page.locator("header.topbar").evaluate((el) => el.getBoundingClientRect().height);
    expect(h, `map top bar at ${width}`).toBeLessThanOrEqual(48);
  }
});

// #185: the open menu fills the screen, so a tap on its empty space closes it.
test("a tap on the empty part of the phone menu closes it", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/docs.html");
  await page.locator(".nav-toggle").click();
  const links = page.locator("header.topbar nav a");
  await expect(links.first()).toBeVisible();
  const nav = (await page.locator("header.topbar nav").boundingBox())!;
  await page.mouse.click(nav.x + nav.width / 2, nav.y + nav.height - 20);
  await expect(links.first()).toBeHidden();
  await expect(page).toHaveURL(/\/docs(\.html)?$/);
});

// #189: keyboard focus moves into the open phone menu and stays there.
test("the phone menu takes keyboard focus while it is open", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/docs.html");
  const toggle = page.locator(".nav-toggle");
  await toggle.focus();
  await page.keyboard.press("Enter");
  const focused = () => page.evaluate(() => document.activeElement!.textContent!.trim());
  expect(await focused()).toBe("about");
  await page.keyboard.press("Tab");
  expect(await focused()).toBe("vs VARA");
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Shift+Tab");
  await expect(toggle).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  expect(await focused()).toBe("download");
  await page.keyboard.press("Tab");
  await expect(toggle).toBeFocused();
  await page.keyboard.press("Tab");
  expect(await focused()).toBe("about");
  await page.keyboard.press("Escape");
  await expect(page.locator("header.topbar nav a").first()).toBeHidden();
  await expect(toggle).toBeFocused();
});

// The hub status link lives in the footer on every page.
test("every page has the hub status link in its footer", async ({ page }) => {
  await page.route(/unpkg|arcgisonline|cartocdn|7380|7373|open-meteo|kc2g|github\.com\/repos/, (r) => r.abort());
  for (const [path] of PAGES) {
    await page.goto(path);
    const link = page.locator('footer a[href="/status.html"]');
    await expect(link, path).toHaveCount(1);
    await expect(page.locator('header.topbar nav a[href="/status.html"]'), path).toHaveCount(0);
  }
});

// Old guide URLs still work: they redirect to the new page.
for (const [from, to] of [
  ["/guides.html", /\/docs\.html#guides$/],
  ["/guides/windows.html", /\/guides\/install\.html#windows$/],
  ["/guides/macos.html", /\/guides\/install\.html#macos$/],
  ["/guides/linux.html", /\/guides\/install\.html#linux$/],
  ["/docs/try.html", /\/guides\/try\.html$/],
] as [string, RegExp][]) {
  test(from + " redirects to its new home", async ({ page }) => {
    await page.goto(from);
    await expect(page).toHaveURL(to);
  });
}
