// Mosaik's page motion: things come out of a blur as they reach the screen, the headline word
// by word, big lines turn white word by word as the page scrolls, the phone beside the steps
// shows each step's screen, the FAQ opens softly. Light on purpose: the page scrolls on its own,
// one pass per frame for the effects, only transforms, opacity and colours, no blur while
// scrolling. Nothing moves for people who asked their
// device for less motion.
(function () {
  window.mosaikMotion = true;
  var still = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  var root = document.documentElement;

  // The headline, word by word.
  var headline = document.querySelector(".headline");
  if (headline) {
    headline.querySelectorAll(".w").forEach(function (w, i) { w.style.setProperty("--d", (0.08 + i * 0.07) + "s"); });
    // After one paint (so the words start hidden), even when frames are held back.
    var go = function () { headline.classList.add("in"); };
    requestAnimationFrame(function () { requestAnimationFrame(go); });
    setTimeout(go, 120);
  }

  // Out of the blur, a little after one another when they come in together.
  var items = document.querySelectorAll(".reveal");
  if (still || !("IntersectionObserver" in window)) {
    items.forEach(function (el) { el.classList.add("in"); });
  } else {
    var seen = new IntersectionObserver(function (entries) {
      var n = 0;
      entries.forEach(function (en) {
        if (!en.isIntersecting) return;
        var el = en.target;
        if (!el.style.getPropertyValue("--d")) el.style.setProperty("--d", (n++ * 0.08) + "s");
        el.classList.add("in");
        seen.unobserve(el);
      });
    }, { rootMargin: "0px 0px -8% 0px", threshold: 0.12 });
    items.forEach(function (el) { seen.observe(el); });
  }
  // The hero's first lines show at once (they are in view on arrival).
  document.querySelectorAll(".hero .reveal").forEach(function (el, i) {
    el.style.setProperty("--d", (0.45 + i * 0.12) + "s");
    el.classList.add("in");
  });

  // The steps: the one in the middle of the screen lights up and the phone shows its screen.
  var steps = document.querySelectorAll(".step");
  var phone = document.querySelector(".story-device");
  if (steps.length && phone) {
    var show = function (step) {
      steps.forEach(function (s) { s.classList.toggle("active", s === step); });
      var name = step.getAttribute("data-screen");
      phone.querySelectorAll("img").forEach(function (img) { img.classList.toggle("on", img.getAttribute("data-screen") === name); });
    };
    show(steps[0]);
    if ("IntersectionObserver" in window) {
      var middle = new IntersectionObserver(function (entries) {
        entries.forEach(function (en) { if (en.isIntersecting) show(en.target); });
      }, { rootMargin: "-45% 0px -45% 0px", threshold: 0 });
      steps.forEach(function (s) { middle.observe(s); });
    }
  }

  // One pass per frame while the page scrolls: words light up, the steps' line runs down, the
  // bar gets its line. Reads first, then writes. (Nothing that moves with the page itself: Chrome
  // scrolls on its own thread, and a script-moved element would trail it by a frame and shake.)
  var bar = document.querySelector(".bar");
  var hero = document.querySelector(".hero-device");
  var stepList = document.querySelector(".steps");
  var lits = [];
  document.querySelectorAll(".lit").forEach(function (el) {
    var ws = el.querySelectorAll(".lw");
    if (ws.length) lits.push({ el: el, words: ws, top: el.getAttribute("data-lit") === "top", count: -1 });
  });
  var frame = function () {
    var vh = window.innerHeight, y = window.scrollY;
    var atEnd = y + vh >= document.documentElement.scrollHeight - 4;
    var counts = lits.map(function (l) {
      var p;
      if (still) p = 1;
      else if (l.top) p = y / (vh * 0.3);
      else {
        var r = l.el.getBoundingClientRect(), from = vh * 0.88, to = vh * 0.38;
        if (r.top > vh || r.bottom < 0) return r.top > vh ? 0 : l.words.length;
        p = (from - r.top) / (from - to + r.height);
        if (atEnd) p = 1;
      }
      return Math.round(Math.max(0, Math.min(1, p)) * l.words.length);
    });
    var stepP = null;
    if (stepList && !still) {
      var sr = stepList.getBoundingClientRect();
      stepP = Math.max(0, Math.min(1, (vh * 0.5 - sr.top) / sr.height));
    }
    lits.forEach(function (l, i) {
      if (counts[i] === l.count) return;
      l.words.forEach(function (w, j) { w.classList.toggle("on", j < counts[i]); });
      l.count = counts[i];
    });
    if (stepP !== null) stepList.style.setProperty("--p", stepP.toFixed(4));
    if (bar) bar.classList.toggle("moved", y > 8);
  };
  var queued = false;
  var onScroll = function () {
    if (queued) return;
    queued = true;
    requestAnimationFrame(function () { queued = false; frame(); });
  };
  window.addEventListener("scroll", onScroll, { passive: true });
  window.addEventListener("resize", onScroll, { passive: true });
  frame();

  // The scrolling itself is the browser's own: it already smooths each notch of a wheel on its
  // own thread, which no script can match (a script that takes the wheel over makes Chrome wait
  // for it, and mixes badly with wheels that send uneven steps). Only the effects above ease.

  // The hero phone leans a little towards the mouse (not on touch screens).
  if (hero && !still && window.matchMedia("(hover: hover) and (pointer: fine)").matches) {
    setTimeout(function () { hero.classList.add("settled"); }, 1800);
    var heroBox = document.querySelector(".hero");
    var leaning = false, lx = 0, ly = 0;
    heroBox.addEventListener("pointermove", function (ev) {
      lx = ev.clientX / window.innerWidth - 0.5;
      ly = ev.clientY / window.innerHeight - 0.5;
      if (leaning) return;
      leaning = true;
      requestAnimationFrame(function () {
        hero.style.setProperty("--ry", (lx * 10).toFixed(2) + "deg");
        hero.style.setProperty("--rx", (-ly * 6).toFixed(2) + "deg");
        leaning = false;
      });
    });
    heroBox.addEventListener("pointerleave", function () {
      hero.style.setProperty("--ry", "0deg");
      hero.style.setProperty("--rx", "0deg");
    });
  }

  // The menu's highlight: on the current page, sliding to the link under the pointer.
  var pill = document.querySelector(".pill");
  if (pill) {
    var mark = document.createElement("span");
    mark.className = "mark";
    pill.insertBefore(mark, pill.firstChild);
    var current = pill.querySelector('a[aria-current="page"]');
    var put = function (a) {
      pill.querySelectorAll("a").forEach(function (x) { x.classList.toggle("under", x === a); });
      if (!a || !a.offsetWidth) { pill.classList.remove("marked"); return; }
      mark.style.width = a.offsetWidth + "px";
      mark.style.transform = "translateX(" + a.offsetLeft + "px)";
      pill.classList.add("marked");
    };
    put(current);
    pill.querySelectorAll("a").forEach(function (a) {
      a.addEventListener("pointerenter", function (ev) { if (ev.pointerType === "mouse") put(a); });
    });
    pill.addEventListener("pointerleave", function () { put(current); });
    window.addEventListener("resize", function () { put(current); });
  }

  // The networks light up one after another, only while they are on screen.
  var names = document.querySelectorAll(".names li");
  if (names.length && !still && "IntersectionObserver" in window) {
    var turn = 0, timer = null;
    var next = function () {
      names.forEach(function (li, i) { li.classList.toggle("on", i === turn % names.length); });
      turn++;
    };
    new IntersectionObserver(function (entries) {
      if (entries[0].isIntersecting) { if (!timer) { next(); timer = setInterval(next, 1100); } }
      else if (timer) { clearInterval(timer); timer = null; }
    }).observe(names[0].parentNode);
  }

  // The FAQ opens and closes at its own height, instead of jumping.
  document.querySelectorAll("details").forEach(function (d) {
    var summary = d.querySelector("summary");
    var body = d.querySelector("summary + div");
    if (!summary || !body || still || !body.animate) return;
    summary.addEventListener("click", function (ev) {
      ev.preventDefault();
      if (d.dataset.moving) return;
      d.dataset.moving = "1";
      if (d.open) {
        var h = body.offsetHeight;
        var close = body.animate([{ height: h + "px", opacity: 1 }, { height: "0px", opacity: 0 }], { duration: 280, easing: "cubic-bezier(0.2,0.7,0.2,1)" });
        close.onfinish = function () { d.open = false; delete d.dataset.moving; };
      } else {
        d.open = true;
        var full = body.offsetHeight;
        var open = body.animate([{ height: "0px", opacity: 0 }, { height: full + "px", opacity: 1 }], { duration: 360, easing: "cubic-bezier(0.2,0.7,0.2,1)" });
        open.onfinish = function () { delete d.dataset.moving; };
      }
    });
  });

  // Docs pages: the side list follows the question being read.
  var links = document.querySelectorAll(".side a");
  if (links.length && "IntersectionObserver" in window) {
    var byId = {};
    links.forEach(function (a) { byId[a.getAttribute("href").slice(1)] = a; });
    var reading = new IntersectionObserver(function (entries) {
      entries.forEach(function (en) {
        if (!en.isIntersecting) return;
        links.forEach(function (a) { a.classList.remove("here"); });
        var a = byId[en.target.id];
        if (a) a.classList.add("here");
      });
    }, { rootMargin: "-20% 0px -70% 0px" });
    document.querySelectorAll(".doc article[id]").forEach(function (art) { reading.observe(art); });
  }

  root.classList.add("motion-ready");
})();
