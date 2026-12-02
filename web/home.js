/* SPDX-License-Identifier: Apache-2.0 */
/* Homepage: install tabs (Linux/macOS, Windows or Android) and the copy button. */
(function () {
  const commands = {
    unix: "curl -fsSL https://weechatradio.com/install.sh | sh",
    win: "irm https://weechatradio.com/install.ps1 | iex",
  };
  const tabs = document.querySelectorAll(".home-install__tab");
  const cmd = document.getElementById("install-cmd");
  const copyBtn = document.getElementById("install-copy");
  const nextSteps = document.querySelectorAll(".home-install__next");
  const cmdRow = document.getElementById("install-cmd-row");
  const apkRow = document.getElementById("install-apk-row");
  if (!tabs.length || !cmd || !copyBtn) return;

  const ua = navigator.userAgent;
  let os = /Android/i.test(ua) ? "android" : /Windows/i.test(ua) ? "win" : "unix";
  let copyTimer;

  function show(next) {
    os = next;
    // Android has no command to copy: show the APK download row instead.
    const isApk = os === "android";
    if (cmdRow) cmdRow.hidden = isApk;
    if (apkRow) apkRow.hidden = !isApk;
    if (!isApk) cmd.textContent = commands[os];
    tabs.forEach((t) => t.setAttribute("aria-pressed", String(t.dataset.os === os)));
    nextSteps.forEach((p) => { p.hidden = p.dataset.os !== os; });
    copyBtn.textContent = "copy";
  }

  tabs.forEach((t) => t.addEventListener("click", () => show(t.dataset.os)));

  copyBtn.addEventListener("click", () => {
    const copy = window.WCR && window.WCR.copyText;
    const finish = (label) => {
      copyBtn.textContent = label;
      clearTimeout(copyTimer);
      copyTimer = setTimeout(() => { copyBtn.textContent = "copy"; }, 1600);
    };
    if (!copy) {
      finish("fail");
      return;
    }
    copy(commands[os]).then((state) => {
      if (state === "copied") {
        finish("copied");
        return;
      }
      const range = document.createRange();
      range.selectNodeContents(cmd);
      const sel = getSelection();
      sel.removeAllRanges();
      sel.addRange(range);
      finish("selected");
    });
  });

  show(os);
})();
