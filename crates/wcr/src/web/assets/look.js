// SPDX-License-Identifier: Apache-2.0
// The page's look (#428): elementary following the device, elementary light
// or dark, or modem73. Kept in this browser only. Loaded in <head> without
// defer so the page never flashes the wrong colours.
(function () {
  const KEY = "wcr-look";
  const root = document.documentElement;
  function apply(v) {
    if (v === "modem73") root.dataset.look = "modem73";
    else delete root.dataset.look;
    if (v === "light" || v === "dark") root.dataset.theme = v;
    else delete root.dataset.theme;
  }
  let look = "system";
  try { look = localStorage.getItem(KEY) || "system"; } catch (e) { /* private window */ }
  apply(look);
  document.addEventListener("DOMContentLoaded", () => {
    const pick = document.getElementById("look-pick");
    if (!pick) return;
    pick.value = look;
    pick.addEventListener("change", () => {
      look = pick.value;
      try { localStorage.setItem(KEY, look); } catch (e) { /* kept for this visit only */ }
      apply(look);
    });
  });
})();
