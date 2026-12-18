function switcher(buttons, select) {
  buttons.forEach(button => button.addEventListener("click", () => {
    buttons.forEach(b => b.setAttribute("aria-pressed", String(b === button)));
    select(button);
  }));
}

// Keep the phone, caption and sliding control on the same transition.
document.querySelectorAll(".story-grid").forEach(story => {
  const buttons = [...story.querySelectorAll("[data-view]")];
  const pictures = [...story.querySelectorAll("[data-screen]")];
  const captions = [...story.querySelectorAll(".captions > div")];
  const phone = story.querySelector(".story-device");
  let current = 0;
  function select(index) {
    const next = Math.max(0, Math.min(buttons.length - 1, index));
    if (next === current) return;
    story.style.setProperty("--direction", Math.sign(next - current));
    story.style.setProperty("--index", next);
    buttons.forEach((button, i) => {
      button.setAttribute("aria-pressed", String(i === next));
      pictures[i].classList.toggle("on", i === next);
      pictures[i].setAttribute("aria-hidden", String(i !== next));
      captions[i].setAttribute("aria-hidden", String(i !== next));
    });
    current = next;
  }
  buttons.forEach((button, i) => {
    pictures[i].loading = "eager";
    pictures[i].setAttribute("aria-hidden", String(i !== current));
    button.onclick = () => select(i);
    button.onkeydown = e => {
      const target = {ArrowLeft:i-1, ArrowRight:i+1, Home:0, End:buttons.length-1}[e.key];
      if (target === undefined) return;
      e.preventDefault();
      select(target);
      buttons[current].focus({preventScroll:true});
    };
  });
  let start;
  phone.onpointerdown = e => {
    if (!e.isPrimary || e.button !== 0) return;
    start = {x:e.clientX, y:e.clientY};
    phone.setPointerCapture(e.pointerId);
  };
  phone.onpointermove = e => {
    if (!start || !e.isPrimary) return;
    const dx = e.clientX - start.x;
    if (Math.abs(dx) < Math.abs(e.clientY - start.y)) return;
    phone.classList.add("dragging");
    phone.style.setProperty("--drag", Math.max(-32,Math.min(32,dx*.38)) + "px");
  };
  phone.onlostpointercapture = () => {
    start = null;
    phone.classList.remove("dragging");
    phone.style.removeProperty("--drag");
  };
  phone.onpointerup = e => {
    if (!start || !e.isPrimary) return;
    const dx = e.clientX - start.x;
    if (Math.abs(dx) > Math.max(30,Math.abs(e.clientY - start.y))) select(current - Math.sign(dx));
  };
});

document.querySelectorAll(".lang").forEach(menu => {
  document.addEventListener("click", e => { if (!menu.contains(e.target)) menu.open = false; });
  menu.onkeydown = e => {
    if (e.key === "Escape") {
      menu.open = false;
      menu.querySelector("summary").focus();
    }
  };
});
document.querySelectorAll(".commands").forEach(box => {
  const code = box.querySelector("code");
  const copy = box.querySelector("[data-copy]");
  const initial = copy.textContent;
  box.querySelector(".switch").hidden = false;
  switcher(box.querySelectorAll(".switch button"), button => {
    code.textContent = button.dataset.code;
    box.querySelector("small").hidden = button.textContent !== "Cursor";
    copy.textContent = initial;
  });
});
document.querySelectorAll("[data-copy]").forEach(copy => {
  const code = copy.parentElement.querySelector("[data-content]");
  const initial = copy.textContent;
  copy.hidden = false;
  copy.onclick = async () => {
    try {
      await navigator.clipboard.writeText(code.textContent);
      copy.textContent = copy.dataset.done;
      setTimeout(() => { copy.textContent = initial; }, 1800);
    } catch {
      // On HTTP mobile previews the Clipboard API may be unavailable.
      const range = document.createRange();
      range.selectNodeContents(code);
      window.getSelection().removeAllRanges();
      window.getSelection().addRange(range);
    }
  };
});

// One seekable timeline for the responsive demo and the silent film export.
// All text comes from the page. No account, microphone or live call is involved.
document.querySelectorAll("#demo").forEach(figure => {
  const get = selector => figure.querySelector(selector);
  const toggle = get(".toggle"), seek = get("input");
  const prompt = get(".input span:last-child"), reply = get(".reply"), result = get(".result");
  const ring = get(".ring"), status = get(".contact small span"), tool = get(".tool");
  const lines = [...figure.querySelectorAll(".exchange p")];
  const levels = [...figure.querySelectorAll(".signal i")];
  const data = new Map([prompt, reply, result, status].map(el => [el, el.textContent]));
  const duration = Number(seek.max);
  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
  let time = 0, previous = 0, frame = 0, visible = false, playing = !reduced;
  // The background's own clock: it never goes back, so a new round doesn't make it jump.
  let drift = 0;
  const clock = t => "0:" + String(Math.floor(t)).padStart(2, "0");
  function type(el, start, length) {
    const text = data.get(el);
    const part = text.slice(0, Math.round(text.length * Math.max(0, (time - start) / length)));
    if (el.textContent !== part) el.textContent = part;
  }
  const silk = get(".silk");
  const ramp = (start, length) => Math.min(1, Math.max(0, (time - start) / length));
  const ease = x => 1 - Math.pow(1 - x, 3);
  function draw(t) {
    time = Math.min(duration, Math.max(0, t));
    if (!reduced) {
      silk.style.transform = `translate3d(${4 * Math.sin(drift * .53)}%,${3 * Math.cos(drift * .7)}%,0) rotate(${drift * .85}deg)`;
    }
    type(prompt, .04, .86);
    prompt.classList.toggle("typing", time < 1.13);
    reply.hidden = time < 1.13;
    type(reply, 1.13, .46);
    ring.hidden = time < 1.9 || time >= 9.35;
    if (!ring.hidden) {
      const progress = reduced ? 1 : ease(ramp(1.9, .42)) * (1 - ramp(9.05, .3) ** 2);
      ring.style.transform = `translateY(${(1-progress)*15}px) scale(${.94+.06*progress})`;
      ring.style.opacity = progress;
      status.textContent = time < 2.9 ? data.get(status) : clock(time - 2.9);
      lines.forEach((line, i) => {
        const start = [2.9, 4.15, 6.96][i];
        const amount = reduced ? Number(time >= start) : ease(ramp(start, .36));
        line.style.gridTemplateRows = amount + "fr";
        line.style.marginTop = (amount * 10) + "px";
        line.style.opacity = amount;
        line.style.transform = `translateY(${(1-amount)*7}px)`;
        line.style.visibility = amount ? "visible" : "hidden";
      });
      levels.forEach((bar, i) => {
        const wave = Math.sin(time * 8 + i * 2.3) ** 2;
        bar.style.transform = `scaleY(${reduced ? .6 : .2 + wave * (time < 2.9 ? .32 : .8)})`;
      });
    }
    tool.hidden = time < 9.35;
    tool.classList.add("done");
    tool.style.opacity = reduced ? 1 : ease(ramp(9.35, .3));
    result.hidden = time < 9.56;
    type(result, 9.56, .58);
    seek.value = time;
    seek.style.setProperty("--played", 100 * time / duration + "%");
    get("time").textContent = clock(time) + " / " + clock(duration);
  }
  function tick(now) {
    if (previous) {
      const step = Math.min(now - previous, 100) / 1000;
      drift += step;
      draw(time + step);
    }
    previous = now;
    if (time >= duration) {
      if (reduced) { playing = false; update(); } else hold();
    } else frame = requestAnimationFrame(tick);
  }
  // At the end, the last image stays 5 seconds, then the demo starts again (while it plays and
  // is on screen; a pause or another tab stops the wait).
  let again = 0;
  function hold() {
    clearTimeout(again);
    again = setTimeout(() => {
      // The last image fades away, the window empties, and the next round fades in.
      const shell = get(".shell"), ease = "cubic-bezier(.2,.75,.2,1)";
      const out = shell.animate([{opacity: 1, transform: "none"}, {opacity: 0, transform: "translateY(-10px)"}],
        {duration: 420, easing: "ease-in", fill: "forwards"});
      out.onfinish = () => {
        draw(0);
        const inn = shell.animate([{opacity: 0, transform: "translateY(10px)"}, {opacity: 1, transform: "none"}],
          {duration: 520, easing: ease, fill: "both"});
        inn.onfinish = () => { out.cancel(); inn.cancel(); };
        setTimeout(update, 180);
      };
    }, 5000);
  }
  function update() {
    cancelAnimationFrame(frame);
    clearTimeout(again);
    previous = 0;
    toggle.classList.toggle("playing", playing);
    toggle.setAttribute("aria-label", playing ? toggle.dataset.pause : toggle.dataset.play);
    if (visible && playing && !document.hidden) {
      if (time >= duration) hold(); else frame = requestAnimationFrame(tick);
    }
  }
  toggle.onclick = () => {
    if (time >= duration) draw(0);
    playing = !playing;
    update();
  };
  get(".restart").onclick = () => { draw(0); playing = true; update(); };
  seek.oninput = () => { draw(Number(seek.value)); previous = 0; };
  document.addEventListener("visibilitychange", update);
  get(".playback").hidden = false;
  figure.classList.add("ready");
  draw(reduced ? 8 : 0);
  new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting && entry.intersectionRatio >= .3;
    update();
  }, {threshold: [0, .3]}).observe(figure);
});

// Reveal each section once. Keep the static layout available without scripting.
if (!matchMedia("(prefers-reduced-motion: reduce)").matches) {
  const appear = new IntersectionObserver(entries => {
    for (const {target, isIntersecting} of entries) {
      if (!isIntersecting) continue;
      appear.unobserve(target);
      if (target.getBoundingClientRect().top < 0) continue;
      target.animate([{opacity:0, transform:"translateY(22px)"}, {opacity:1, transform:"none"}],
        {duration:580, easing:"cubic-bezier(.2,.75,.2,1)"});
    }
  }, {rootMargin:"0px 0px 24px"});
  document.querySelectorAll(".section:not(.pitch),.networks,.doc article").forEach(el => appear.observe(el));
}

// The demo's assistant, named in turn (Claude, Codex, Cursor…): title, window and call together.
// A name is shown only where it fits: one that would add a line to a title on this screen is
// skipped. The word's box follows each name's width, so the line never jumps.
{
  const spots = [...document.querySelectorAll("[data-agents]")];
  const names = spots.length ? spots[0].dataset.agents.split("|") : [];
  const listOf = el => el.dataset.agents.split("|");
  for (const el of spots) {
    const word = document.createElement("span");
    word.className = "agent-word";
    word.textContent = el.textContent;
    el.replaceChildren(word);
  }
  const titles = [...new Set(spots.map(el => el.closest("h1,h2")).filter(Boolean))];
  let usable = names.map((_, i) => i);
  const fit = () => {
    const keep = [];
    names.forEach((_, i) => {
      const ok = titles.every(t => {
        const el = t.querySelector("[data-agents]"), w = el.firstChild, was = w.textContent;
        el.style.width = "";
        const lines = () => Math.round(t.getBoundingClientRect().height);
        w.textContent = listOf(el)[0]; const base = lines();
        w.textContent = listOf(el)[i]; const now = lines();
        w.textContent = was;
        return now <= base;
      });
      if (ok) keep.push(i);
    });
    usable = keep.length ? keep : [0];
  };
  fit();
  addEventListener("resize", () => { fit(); spots.forEach(el => el.style.width = ""); });
  const widthOf = (el, text) => {
    const probe = el.firstChild.cloneNode();
    probe.textContent = text;
    probe.style.cssText = "position:absolute;visibility:hidden;white-space:nowrap";
    el.appendChild(probe);
    const w = probe.getBoundingClientRect().width;
    probe.remove();
    return w;
  };
  if (spots.length > 0 && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
    let at = 0;
    const ease = "cubic-bezier(.2,.75,.2,1)";
    setInterval(() => {
      if (document.hidden || usable.length < 2) return;
      at = (at + 1) % usable.length;
      const i = usable[at];
      spots.forEach(el => {
        const word = el.firstChild, next = listOf(el)[i % listOf(el).length];
        const from = el.getBoundingClientRect().width, to = widthOf(el, next);
        el.style.width = from + "px";
        const out = word.animate([{opacity: 1, transform: "none"}, {opacity: 0, transform: "translateY(-.32em)"}],
          {duration: 220, easing: "ease-in", fill: "forwards"});
        out.onfinish = () => {
          word.textContent = next;
          el.animate([{width: from + "px"}, {width: to + "px"}], {duration: 380, easing: ease}).onfinish = () => { el.style.width = ""; };
          el.style.width = to + "px";
          const inn = word.animate([{opacity: 0, transform: "translateY(.38em)"}, {opacity: 1, transform: "none"}],
            {duration: 420, delay: 60, easing: ease, fill: "both"});
          inn.onfinish = () => { out.cancel(); inn.cancel(); };
        };
      });
    }, 2800);
  }
}
