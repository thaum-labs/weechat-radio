/* SPDX-License-Identifier: Apache-2.0 */
/* Downloads page carousel: prev/next, dots, arrow keys, and scroll-snap swipe. */
(function () {
  const roots = document.querySelectorAll("[data-dl-carousel]");
  if (!roots.length) return;

  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  roots.forEach((root) => {
    const track = root.querySelector(".dl-carousel__track");
    const viewport = root.querySelector(".dl-carousel__viewport");
    const slides = Array.from(root.querySelectorAll(".dl-carousel__slide"));
    const prevBtn = root.querySelector(".dl-carousel__prev");
    const nextBtn = root.querySelector(".dl-carousel__next");
    const dotsWrap = root.querySelector(".dl-carousel__dots");
    if (!track || !slides.length || !prevBtn || !nextBtn || !dotsWrap) return;

    const total = slides.length;
    let index = 0;
    let ticking = false;
    /** While set, index is driven by go(); fromScroll must not snap back mid smooth scroll. */
    let scrollTarget = null;

    function captionOf(slide) {
      const cap = slide.querySelector("figcaption");
      return cap ? cap.textContent.trim() : "";
    }

    const dots = slides.map((slide, i) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "dl-carousel__dot";
      btn.setAttribute("role", "tab");
      btn.setAttribute(
        "aria-label",
        "Show screenshot " + (i + 1) + " of " + total + ": " + captionOf(slide)
      );
      btn.addEventListener("click", () => go(i));
      dotsWrap.appendChild(btn);
      return btn;
    });

    function go(next, instant) {
      index = Math.max(0, Math.min(total - 1, next));
      const behavior = instant || reduceMotion ? "auto" : "smooth";
      const left = slides[index].offsetLeft;
      if (behavior === "smooth") scrollTarget = index;
      else scrollTarget = null;
      track.scrollTo({ left: left, behavior: behavior });
      sync();
      if (behavior === "auto") scrollTarget = null;
    }

    function sync() {
      slides.forEach((slide, i) => {
        const on = i === index;
        slide.setAttribute("aria-hidden", on ? "false" : "true");
        const link = slide.querySelector("a");
        if (link) link.tabIndex = on ? 0 : -1;
      });
      dots.forEach((dot, i) => {
        if (i === index) dot.setAttribute("aria-current", "true");
        else dot.removeAttribute("aria-current");
      });
      prevBtn.disabled = index === 0;
      nextBtn.disabled = index === total - 1;
    }

    function fromScroll() {
      if (scrollTarget !== null) return;
      const x = track.scrollLeft;
      let best = 0;
      let bestDist = Infinity;
      slides.forEach((slide, i) => {
        const d = Math.abs(slide.offsetLeft - x);
        if (d < bestDist) { bestDist = d; best = i; }
      });
      if (best !== index) {
        index = best;
        sync();
      }
    }

    function onScrollEnd() {
      scrollTarget = null;
      fromScroll();
    }

    function maybeFinishProgrammaticScroll() {
      if (scrollTarget === null) return;
      const x = track.scrollLeft;
      const left = slides[scrollTarget].offsetLeft;
      if (Math.abs(left - x) < 2) {
        scrollTarget = null;
        fromScroll();
      }
    }

    prevBtn.addEventListener("click", () => go(index - 1));
    nextBtn.addEventListener("click", () => go(index + 1));

    track.addEventListener(
      "scroll",
      () => {
        if (ticking) return;
        ticking = true;
        requestAnimationFrame(() => {
          ticking = false;
          maybeFinishProgrammaticScroll();
          fromScroll();
        });
      },
      { passive: true }
    );
    track.addEventListener("scrollend", onScrollEnd);

    viewport.addEventListener("keydown", (event) => {
      if (event.key === "ArrowLeft") {
        event.preventDefault();
        go(index - 1);
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        go(index + 1);
      } else if (event.key === "Home") {
        event.preventDefault();
        go(0);
      } else if (event.key === "End") {
        event.preventDefault();
        go(total - 1);
      }
    });

    root.addEventListener("keydown", (event) => {
      if (event.target === viewport) return;
      if (event.key === "ArrowLeft") {
        event.preventDefault();
        go(index - 1);
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        go(index + 1);
      }
    });

    window.addEventListener("resize", () => go(index, true));

    go(0, true);
  });
})();
