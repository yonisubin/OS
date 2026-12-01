// Main thread: terminal, keyboard, buttons. The machine runs in worker.js.
"use strict";

const term = new MiniTerminal(document.getElementById("term"));
window.term = term; // for automated tests
const termEl = document.getElementById("term");
const kbd = document.getElementById("kbd");
const statusEl = document.getElementById("status");
const btnSelftest = document.getElementById("btn-selftest");
const btnReboot = document.getElementById("btn-reboot");
const btnReset = document.getElementById("btn-reset");
const btnView = document.getElementById("btn-view");
const screenWrap = document.getElementById("screen-wrap");
const screenEl = document.getElementById("screen");
const enc = new TextEncoder();

function setStatus(text, kind = "") {
  statusEl.textContent = text;
  statusEl.className = "status" + (kind ? " " + kind : "");
}

const worker = new Worker("worker.js");
worker.onmessage = (e) => {
  const m = e.data;
  if (RuxDisplay.message(m)) {
    if (m.type === "display") btnView.hidden = !RuxDisplay.available;
    return;
  }
  if (m.type === "display-active") {
    // The guest's desktop is up: show it, unless the user picked a view.
    window.displayActive = true;
    if (!userPickedView) showScreen(true);
    return;
  }
  switch (m.type) {
    case "output": term.write(m.data); break;
    case "status": setStatus(m.text, m.kind); break;
    case "selftest":
      btnSelftest.disabled = false;
      setStatus(m.passed ? "Self-test PASSED" : "Self-test FAILED", m.passed ? "ok" : "bad");
      window.selftestResult = m.passed ? "PASS" : "FAIL";
      break;
    case "poweroff":
      setStatus("Powered off. Press Reboot to start again.");
      break;
  }
};
RuxDisplay.init(worker, screenEl, () => focusInput());
window.display = RuxDisplay; // for automated tests
// The console size cannot be detected over a serial line, so it is passed
// to the kernel as boot arguments.
worker.postMessage({
  type: "start",
  display: RuxDisplay.size(),
  ttyArgs: `tty.rows=${term.rows} tty.cols=${term.cols}`,
});

// ---- keyboard ----
let ctrl = false;
const ctrlBtn = document.querySelector('[data-mod="ctrl"]');

function send(s) {
  if (ctrl && s.length === 1) {
    const c = s.toUpperCase().charCodeAt(0);
    if (c >= 64 && c < 96) s = String.fromCharCode(c - 64);
    ctrl = false;
    ctrlBtn.classList.remove("on");
  }
  worker.postMessage({ type: "input", data: enc.encode(s) });
}

const KEYS = {
  esc: "\x1b", tab: "\t", up: "\x1b[A", down: "\x1b[B", left: "\x1b[D", right: "\x1b[C",
  home: "\x1b[H", end: "\x1b[F", pgup: "\x1b[5~", pgdn: "\x1b[6~", del: "\x1b[3~",
};

function focusInput() {
  kbd.focus({ preventScroll: true });
}

termEl.addEventListener("click", focusInput);
kbd.addEventListener("focus", () => termEl.classList.add("focused"));
kbd.addEventListener("blur", () => termEl.classList.remove("focused"));

kbd.addEventListener("keydown", (e) => {
  if (RuxDisplay.active) { RuxDisplay.keydown(e); return; }
  if (e.isComposing) return;
  let s = null;
  if (e.key === "Enter") s = "\r";
  else if (e.key === "Backspace") s = "\x7f";
  else if (e.key === "Tab") s = "\t";
  else if (e.key === "Escape") s = "\x1b";
  else if (e.key === "ArrowUp") s = KEYS.up;
  else if (e.key === "ArrowDown") s = KEYS.down;
  else if (e.key === "ArrowLeft") s = KEYS.left;
  else if (e.key === "ArrowRight") s = KEYS.right;
  else if (e.key === "Home") s = KEYS.home;
  else if (e.key === "End") s = KEYS.end;
  else if (e.key === "PageUp") s = KEYS.pgup;
  else if (e.key === "PageDown") s = KEYS.pgdn;
  else if (e.key === "Delete") s = KEYS.del;
  else if (e.ctrlKey && e.key.length === 1) {
    const c = e.key.toUpperCase().charCodeAt(0);
    if (c >= 64 && c < 96) s = String.fromCharCode(c - 64);
    else if (e.key === " ") s = "\0";
  } else if (e.altKey && e.key.length === 1) s = "\x1b" + e.key;
  if (s !== null) {
    e.preventDefault();
    send(s);
  }
});

kbd.addEventListener("keyup", (e) => {
  if (RuxDisplay.active) RuxDisplay.keyup(e);
});
kbd.addEventListener("blur", () => RuxDisplay.releaseAll());

// Printable text (desktop typing, mobile keyboards, paste, dictation).
kbd.addEventListener("input", () => {
  const v = kbd.value;
  kbd.value = "";
  if (!v) return;
  if (RuxDisplay.active) RuxDisplay.type(v);
  else send(v.replace(/\n/g, "\r"));
});

document.getElementById("keys").addEventListener("click", (e) => {
  const b = e.target.closest("button");
  if (!b) return;
  if (b.dataset.action === "kbd") {
    if (document.activeElement === kbd) kbd.blur();
    else focusInput();
    return;
  }
  if (RuxDisplay.active) {
    ctrlBtn.classList.toggle("on", RuxDisplay.keyBar(b));
  } else if (b.dataset.mod === "ctrl") {
    ctrl = !ctrl;
    b.classList.toggle("on", ctrl);
  } else if (b.dataset.key) {
    send(KEYS[b.dataset.key]);
  } else if (b.dataset.seq) {
    send(b.dataset.seq);
  }
  focusInput();
});

// ---- buttons ----
let userPickedView = false;
const coarse = window.matchMedia && window.matchMedia("(pointer: coarse)").matches;
function showScreen(on) {
  screenWrap.hidden = !on;
  RuxDisplay.show(on);
  btnView.textContent = on ? "Terminal" : "Screen";
  btnView.classList.toggle("on", on);
  // On touch screens focusing would pop up the soft keyboard over the
  // screen; the key bar's keyboard button does that on request.
  if (!(on && coarse)) focusInput();
}
btnView.addEventListener("click", () => {
  userPickedView = true;
  showScreen(!RuxDisplay.active);
});
window.showScreen = showScreen; // for automated tests

btnSelftest.addEventListener("click", () => {
  btnSelftest.disabled = true;
  window.selftestResult = "RUNNING";
  setStatus("Running self-test…");
  term.write("\r\n--- self-test: rebooting with init.test=1 ---\r\n");
  worker.postMessage({ type: "selftest" });
});
btnReboot.addEventListener("click", () => {
  term.write("\r\n--- reboot ---\r\n");
  worker.postMessage({ type: "reboot" });
  focusInput();
});
btnReset.addEventListener("click", () => {
  if (!confirm("Discard all changes to the Rux32 disk and reboot?")) return;
  term.write("\r\n--- disk reset ---\r\n");
  worker.postMessage({ type: "reset-disk" });
});

// Offline support.
if ("serviceWorker" in navigator && location.protocol !== "file:") {
  navigator.serviceWorker.register("sw.js").catch(() => {});
}

focusInput();
