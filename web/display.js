// The Rux32 screen: a canvas showing the emulated virtio GPU, with keyboard,
// mouse and touch input sent to the virtio keyboard and tablet.
//
// The worker draws into the canvas directly when the browser supports
// OffscreenCanvas; otherwise it posts changed rectangles ("frame").
"use strict";

const RuxDisplay = (() => {
  // KeyboardEvent.code -> Linux key code.
  const CODES = {
    Escape: 1, Minus: 12, Equal: 13, Backspace: 14, Tab: 15,
    BracketLeft: 26, BracketRight: 27, Enter: 28, ControlLeft: 29,
    Semicolon: 39, Quote: 40, Backquote: 41, ShiftLeft: 42, Backslash: 43,
    Comma: 51, Period: 52, Slash: 53, ShiftRight: 54, NumpadMultiply: 55,
    AltLeft: 56, Space: 57, CapsLock: 58, F11: 87, F12: 88, NumpadEnter: 96,
    ControlRight: 97, AltRight: 100, Home: 102, ArrowUp: 103, PageUp: 104,
    ArrowLeft: 105, ArrowRight: 106, End: 107, ArrowDown: 108, PageDown: 109,
    Insert: 110, Delete: 111, MetaLeft: 125, MetaRight: 126, ContextMenu: 127,
  };
  "1234567890".split("").forEach((d, i) => (CODES["Digit" + d] = 2 + i));
  "QWERTYUIOP".split("").forEach((c, i) => (CODES["Key" + c] = 16 + i));
  "ASDFGHJKL".split("").forEach((c, i) => (CODES["Key" + c] = 30 + i));
  "ZXCVBNM".split("").forEach((c, i) => (CODES["Key" + c] = 44 + i));
  for (let i = 1; i <= 10; i++) CODES["F" + i] = 58 + i;

  // Characters (US layout) -> [code, shift], for text from on-screen
  // keyboards, which often report no key codes.
  const CHARS = { "\n": [28, false], "\t": [15, false], " ": [57, false] };
  [
    ["1234567890-=", "!@#$%^&*()_+", 2],
    ["qwertyuiop[]", "QWERTYUIOP{}", 16],
    ["asdfghjkl;'`", 'ASDFGHJKL:"~', 30],
    ["\\zxcvbnm,./", "|ZXCVBNM<>?", 43],
  ].forEach(([plain, shifted, first]) => {
    [...plain].forEach((c, i) => (CHARS[c] = [first + i, false]));
    [...shifted].forEach((c, i) => (CHARS[c] = [first + i, true]));
  });

  const KEY_LEFTCTRL = 29, KEY_LEFTSHIFT = 42;
  const BAR_KEYS = { esc: 1, tab: 15, up: 103, down: 108, left: 105, right: 106 };
  const BUTTONS = [0x110, 0x112, 0x111]; // mouse button 0/1/2 -> left/middle/right

  let worker = null;
  let canvas = null;
  let ctx = null; // main-thread drawing when there is no OffscreenCanvas
  let width = 0, height = 0;
  let ctrlLatch = false; // the key bar's Ctrl applies to the next key
  const down = new Set();

  const api = {
    active: false,
    available: false,
  };

  function key(code, isDown) {
    worker.postMessage({ type: "key", code, down: isDown });
  }

  function tap(code, shift) {
    const ctrl = ctrlLatch;
    if (ctrl) key(KEY_LEFTCTRL, true);
    if (shift) key(KEY_LEFTSHIFT, true);
    key(code, true);
    key(code, false);
    if (shift) key(KEY_LEFTSHIFT, false);
    if (ctrl) {
      key(KEY_LEFTCTRL, false);
      ctrlLatch = false;
    }
  }

  /// Types text (US layout); control characters ^A..^Z become Ctrl+letter.
  api.type = (text) => {
    for (const ch of text) {
      const c = ch.charCodeAt(0);
      if (ch === "\r") tap(28, false);
      else if (ch === "\x7f" || ch === "\b") tap(14, false);
      else if (ch === "\x1b") tap(1, false);
      else if (CHARS[ch]) tap(...CHARS[ch]);
      else if (c >= 1 && c <= 26) {
        key(KEY_LEFTCTRL, true);
        tap(CHARS[String.fromCharCode(c + 96)][0], false);
        key(KEY_LEFTCTRL, false);
      }
    }
  };

  /// A button of the on-screen key bar (see index.html).
  api.keyBar = (b) => {
    if (b.dataset.mod === "ctrl") {
      ctrlLatch = !ctrlLatch;
      return ctrlLatch;
    }
    if (b.dataset.key) tap(BAR_KEYS[b.dataset.key], false);
    else if (b.dataset.seq) api.type(b.dataset.seq);
    return ctrlLatch;
  };

  /// Physical keys (desktop keyboards). Returns true if handled.
  api.keydown = (e) => {
    const code = CODES[e.code];
    if (code === undefined || e.isComposing) return false;
    e.preventDefault();
    if (e.repeat) return true; // the guest does its own auto-repeat
    down.add(code);
    key(code, true);
    return true;
  };

  api.keyup = (e) => {
    const code = CODES[e.code];
    if (code === undefined) return false;
    e.preventDefault();
    down.delete(code);
    key(code, false);
    return true;
  };

  /// Releases held keys (when focus leaves, so nothing stays stuck).
  api.releaseAll = () => {
    for (const code of down) key(code, false);
    down.clear();
  };

  function fit() {
    if (!width || canvas.hidden) return;
    const box = canvas.parentElement.getBoundingClientRect();
    const scale = Math.min(box.width / width, box.height / height);
    canvas.style.width = Math.floor(width * scale) + "px";
    canvas.style.height = Math.floor(height * scale) + "px";
  }

  function pos(e) {
    const r = canvas.getBoundingClientRect();
    const x = Math.floor(((e.clientX - r.left) * width) / r.width);
    const y = Math.floor(((e.clientY - r.top) * height) / r.height);
    return [Math.max(0, Math.min(width - 1, x)), Math.max(0, Math.min(height - 1, y))];
  }

  function pointer(e) {
    const [x, y] = pos(e);
    worker.postMessage({ type: "pointer", x, y });
  }

  /// Picks a display size for this device.
  api.size = () => {
    const small = Math.min(screen.width, screen.height) < 600;
    return small ? [640, 480] : [800, 600];
  };

  /// Sets up the canvas; call before the worker boots the machine.
  api.init = (w, el, focus) => {
    worker = w;
    canvas = el;
    if (canvas.transferControlToOffscreen) {
      const off = canvas.transferControlToOffscreen();
      worker.postMessage({ type: "canvas", canvas: off }, [off]);
    } else {
      ctx = canvas.getContext("2d");
    }
    // Touch: a tap clicks, dragging drags with the left button, and a long
    // press (half a second without moving) is a right click.
    let touch = null; // { x, y, timer, dragging, done }
    const button = (b, down) => worker.postMessage({ type: "button", button: b, down });
    canvas.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      canvas.setPointerCapture(e.pointerId);
      pointer(e);
      if (e.pointerType === "touch") {
        if (touch) clearTimeout(touch.timer);
        touch = { x: e.clientX, y: e.clientY, dragging: false, done: false };
        touch.timer = setTimeout(() => {
          if (touch && !touch.dragging) {
            touch.done = true;
            button(0x111, true);
            button(0x111, false);
          }
        }, 500);
        return;
      }
      button(BUTTONS[e.button] ?? 0x110, true);
      // Keyboard focus for mouse users.
      if (e.pointerType === "mouse") focus();
    });
    canvas.addEventListener("pointerup", (e) => {
      pointer(e);
      if (e.pointerType === "touch" && touch) {
        clearTimeout(touch.timer);
        if (!touch.done) {
          if (!touch.dragging) button(0x110, true);
          button(0x110, false);
        }
        touch = null;
        return;
      }
      button(BUTTONS[e.button] ?? 0x110, false);
    });
    canvas.addEventListener("pointercancel", () => {
      if (touch) {
        clearTimeout(touch.timer);
        if (touch.dragging) button(0x110, false);
        touch = null;
      }
    });
    canvas.addEventListener("pointermove", (e) => {
      if (e.pointerType === "touch" && touch && !touch.done) {
        if (!touch.dragging && Math.hypot(e.clientX - touch.x, e.clientY - touch.y) > 8) {
          touch.dragging = true;
          clearTimeout(touch.timer);
          button(0x110, true);
        }
        if (touch.dragging) pointer(e);
        return;
      }
      if (e.pointerType === "mouse" || e.buttons) pointer(e);
    });
    canvas.addEventListener("contextmenu", (e) => e.preventDefault());
    canvas.addEventListener("wheel", (e) => {
      e.preventDefault();
      if (e.deltaY) worker.postMessage({ type: "wheel", delta: e.deltaY < 0 ? 1 : -1 });
    }, { passive: false });
    window.addEventListener("resize", fit);
  };

  /// Worker messages for the display; returns true if handled.
  api.message = (m) => {
    if (m.type === "display") {
      width = m.width;
      height = m.height;
      api.available = width > 0;
      if (ctx) {
        canvas.width = width;
        canvas.height = height;
      }
      canvas.style.aspectRatio = `${width} / ${height}`;
      fit();
      return true;
    }
    if (m.type === "frame" && ctx) {
      for (const r of m.rects) ctx.putImageData(new ImageData(r.data, r.w, r.h), r.x, r.y);
      return true;
    }
    return false;
  };

  api.show = (on) => {
    api.active = on;
    canvas.hidden = !on;
    if (!on) api.releaseAll();
    fit();
  };

  return api;
})();
