// Runs the rux-emu WebAssembly machine and persists disk changes in
// IndexedDB (as 4 KiB blocks on top of the downloaded base image).
"use strict";

const BLOCK = 4096;
let wasm = null;
let base = null; // { version, ram_mb }
let timer = null;
let running = false;
let selftest = null; // { text: "" } while a self-test runs
let display = [0, 0]; // requested display size (0 x 0 = none)
let screenCtx = null; // OffscreenCanvas 2D context from the page, if any
let screenActive = false; // something other than black was drawn
const pendingBlocks = new Set();
let lastPersist = 0;

function post(m, transfer) { self.postMessage(m, transfer || []); }
function status(text, kind) { post({ type: "status", text, kind }); }

// ---- IndexedDB ----
function openDb() {
  return new Promise((resolve, reject) => {
    const r = indexedDB.open("rux32", 1);
    r.onupgradeneeded = () => {
      r.result.createObjectStore("blocks");
      r.result.createObjectStore("meta");
    };
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
}
let dbp = null;
function db() { return (dbp ??= openDb()); }
async function tx(store, mode, fn) {
  const d = await db();
  return new Promise((resolve, reject) => {
    const t = d.transaction(store, mode);
    const res = fn(t.objectStore(store));
    t.oncomplete = () => resolve(res && "result" in res ? res.result : undefined);
    t.onerror = () => reject(t.error);
  });
}
async function loadSavedBlocks(version) {
  try {
    const meta = await tx("meta", "readonly", (s) => s.get("version"));
    if (meta !== version) {
      await tx("blocks", "readwrite", (s) => s.clear());
      await tx("meta", "readwrite", (s) => s.put(version, "version"));
      return new Map();
    }
    const d = await db();
    return await new Promise((resolve) => {
      const out = new Map();
      const c = d.transaction("blocks").objectStore("blocks").openCursor();
      c.onsuccess = () => {
        const cur = c.result;
        if (cur) { out.set(cur.key, cur.value); cur.continue(); } else resolve(out);
      };
      c.onerror = () => resolve(out);
    });
  } catch { return new Map(); }
}

// ---- wasm helpers ----
function mem() { return new Uint8Array(wasm.memory.buffer); }
function copyIn(bytes) {
  const p = wasm.wasm_alloc(bytes.length);
  mem().set(bytes, p);
  return [p, bytes.length];
}

function expandSparse(buf) {
  const v = new DataView(buf);
  const magic = new TextDecoder().decode(new Uint8Array(buf, 0, 8));
  if (magic !== "RUXSPRS1") throw new Error("bad disk image");
  const total = v.getUint32(8, true), bs = v.getUint32(12, true), n = v.getUint32(16, true);
  const disk = new Uint8Array(total);
  let o = 20;
  for (let i = 0; i < n; i++) {
    const idx = v.getUint32(o, true);
    disk.set(new Uint8Array(buf, o + 4, bs), idx * bs);
    o += 4 + bs;
  }
  return disk;
}

async function boot(bootargs) {
  status("Downloading Rux32…");
  base = await (await fetch("version.json", { cache: "no-cache" })).json();
  const [wasmBytes, kernel, sparse] = await Promise.all([
    fetch("rux-emu.wasm").then((r) => r.arrayBuffer()),
    fetch("kernel.elf").then((r) => r.arrayBuffer()),
    fetch("disk.sparse").then((r) => r.arrayBuffer()),
  ]);
  const { instance } = await WebAssembly.instantiate(wasmBytes, {});
  wasm = instance.exports;
  const disk = expandSparse(sparse);
  const saved = await loadSavedBlocks(base.version);
  for (const [idx, data] of saved) disk.set(data, idx * BLOCK);
  status(saved.size ? `Booting (restored ${saved.size} changed disk blocks)…` : "Booting…");
  const k = copyIn(new Uint8Array(kernel));
  const d = copyIn(disk);
  const a = copyIn(new TextEncoder().encode(bootargs || ""));
  wasm.machine_set_display(display[0], display[1]);
  const ok = wasm.machine_new(k[0], k[1], d[0], d[1], a[0], a[1], base.ram_mb);
  wasm.wasm_free(k[0], k[1]); wasm.wasm_free(d[0], d[1]); wasm.wasm_free(a[0], a[1]);
  if (!ok) { status("Could not start the kernel", "bad"); return; }
  announceDisplay();
  status("Running", "ok");
  start();
}

// ---- display ----
function announceDisplay() {
  const width = wasm.display_width(), height = wasm.display_height();
  if (screenCtx) {
    screenCtx.canvas.width = width;
    screenCtx.canvas.height = height;
  }
  screenActive = false;
  post({ type: "display", width, height });
}

function drawDamage() {
  const n = wasm.display_damage();
  if (!n) return;
  const rects = Array.from(new Uint32Array(wasm.memory.buffer, wasm.damage_ptr(), n * 4));
  const frames = [];
  for (let i = 0; i < n; i++) {
    const [x, y, w, h] = rects.slice(4 * i, 4 * i + 4);
    const p = wasm.display_rect(x, y, w, h);
    const data = new Uint8ClampedArray(wasm.memory.buffer.slice(p, p + w * h * 4));
    if (!screenActive) {
      // Tell the page once the guest draws something (the desktop started).
      for (let k = 0; k < data.length; k += 4 * 61) {
        if (data[k] | data[k + 1] | data[k + 2]) {
          screenActive = true;
          post({ type: "display-active" });
          break;
        }
      }
    }
    if (screenCtx) screenCtx.putImageData(new ImageData(data, w, h), x, y);
    else frames.push({ x, y, w, h, data });
  }
  if (frames.length) post({ type: "frame", rects: frames }, frames.map((f) => f.data.buffer));
}

/// Runs the machine soon after input, even if it was idle.
function kick() {
  if (running && timer) { clearTimeout(timer); timer = null; soon(); }
}

function reboot(bootargs) {
  stop();
  const a = copyIn(new TextEncoder().encode(bootargs ?? "quiet"));
  wasm.machine_reboot(a[0], a[1]);
  wasm.wasm_free(a[0], a[1]);
  announceDisplay();
  status(selftest ? "Running self-test…" : "Running", selftest ? "" : "ok");
  start();
}

// ---- run loop ----
const chan = new MessageChannel();
chan.port1.onmessage = () => loop();
function soon() { chan.port2.postMessage(0); }
function start() { running = true; soon(); }
function stop() { running = false; if (timer) { clearTimeout(timer); timer = null; } }

function drainOutput() {
  const n = wasm.output_len();
  if (!n) return;
  const out = mem().slice(wasm.output_ptr(), wasm.output_ptr() + n);
  wasm.output_clear();
  if (selftest) selftest.text += new TextDecoder().decode(out);
  post({ type: "output", data: out }, [out.buffer]);
}

function collectDirty() {
  const n = wasm.dirty_len();
  if (!n) return;
  const list = new Uint32Array(wasm.memory.buffer, wasm.dirty_ptr(), n);
  for (const s of list) pendingBlocks.add(Math.floor((s * 512) / BLOCK));
  wasm.dirty_clear();
}

async function persist() {
  if (!pendingBlocks.size || selftest) return;
  const blocks = [...pendingBlocks];
  pendingBlocks.clear();
  const disk = mem();
  const dp = wasm.disk_ptr();
  const data = blocks.map((b) => disk.slice(dp + b * BLOCK, dp + (b + 1) * BLOCK));
  try {
    await tx("blocks", "readwrite", (s) => blocks.forEach((b, i) => s.put(data[i], b)));
  } catch { /* storage may be unavailable (private mode) */ }
}

// ---- network: the gateway's HTTP proxy, served with fetch() ----
// Headers a page may not set (the browser supplies its own).
const FORBIDDEN = /^(accept-charset|accept-encoding|connection|content-length|cookie2?|date|dnt|expect|host|keep-alive|origin|referer|te|trailer|transfer-encoding|upgrade|via|user-agent|proxy-.*|sec-.*)$/i;

function pumpHttp() {
  for (;;) {
    const id = wasm.net_next_request();
    if (!id) return;
    const raw = mem().slice(wasm.net_request_ptr(), wasm.net_request_ptr() + wasm.net_request_len());
    const end = raw.findIndex((b, i) => b === 10 && raw[i + 1] === 10);
    const head = new TextDecoder().decode(raw.subarray(0, end)).split("\n");
    const body = raw.subarray(end + 2);
    const [method, url] = head;
    const headers = new Headers();
    for (const l of head.slice(2)) {
      const t = l.indexOf("\t");
      if (t > 0 && !FORBIDDEN.test(l.slice(0, t))) {
        try { headers.append(l.slice(0, t), l.slice(t + 1)); } catch { /* invalid header */ }
      }
    }
    const init = { method, headers, redirect: "manual", cache: "no-store" };
    if (method !== "GET" && method !== "HEAD") init.body = body;
    fetch(url, init).then(async (r) => {
      // An opaque redirect (manual mode) has status 0: report a plain 302.
      const status = r.type === "opaqueredirect" ? 302 : r.status;
      let meta = (r.statusText || (status === 302 ? "Found" : "OK")) + "\n";
      r.headers.forEach((v, k) => { meta += `${k}\t${v}\n`; });
      const data = new Uint8Array(method === "HEAD" ? 0 : await r.arrayBuffer());
      respond(id, status, meta, data);
    }).catch((e) => {
      const text = `Rux32 browser gateway: could not fetch ${url}\n` +
        `The browser blocked the request or the site is unreachable. In a web page, only ` +
        `this site and sites that allow cross-origin requests (CORS) can be reached.\n(${e})\n`;
      respond(id, 502, "Bad Gateway\ncontent-type\ttext/plain\n", new TextEncoder().encode(text));
    });
  }
}

function respond(id, status, meta, data) {
  if (!wasm) return;
  const m = copyIn(new TextEncoder().encode(meta));
  const d = copyIn(data);
  wasm.net_response(id, status, m[0], m[1], d[0], d[1]);
  wasm.wasm_free(m[0], m[1]); wasm.wasm_free(d[0], d[1]);
  if (running) soon();
}

function loop() {
  if (!running) return;
  const t0 = performance.now();
  let st = 0;
  while (performance.now() - t0 < 16) {
    st = wasm.machine_run(100000, performance.now(), Date.now());
    if (st !== 0) break;
  }
  drainOutput();
  drawDamage();
  pumpHttp();
  collectDirty();
  if (performance.now() - lastPersist > 1000) { lastPersist = performance.now(); persist(); }
  if (selftest) checkSelftest();
  if (st === 0) soon();
  else if (st === 1) {
    const wait = Math.max(0, Math.min(50, wasm.machine_wake_at() - performance.now()));
    timer = setTimeout(() => { timer = null; loop(); }, wait);
  } else if (st === 2) {
    running = false;
    persist();
    if (selftest) finishSelftest();
    else post({ type: "poweroff" });
  } else if (st === 3) {
    persist();
    reboot(QUIET());
  }
}

function checkSelftest() {
  const t = selftest.text;
  if (t.includes("[init] all tests passed") || t.includes("[init] tests FAILED")) {
    // init powers off right after printing; finish when it does.
  }
}

function finishSelftest() {
  const passed = selftest.text.includes("[init] all tests passed");
  selftest = null;
  post({ type: "selftest", passed });
  reboot(QUIET());
}

// Standard boot arguments: quiet, plus the terminal size from the page.
let ttyArgs = "";
// net.proxy= makes /etc/profile point http_proxy/https_proxy at the
// gateway's HTTP proxy, the browser's only way out.
const QUIET = () => ("quiet init.autologin=user net.proxy=http://10.0.2.2:3128 " + ttyArgs).trim();

self.onmessage = async (e) => {
  const m = e.data;
  switch (m.type) {
    case "canvas":
      screenCtx = m.canvas.getContext("2d");
      break;
    case "key":
      if (wasm) { wasm.input_key(m.code, m.down ? 1 : 0); kick(); }
      break;
    case "pointer":
      if (wasm) { wasm.input_pointer(m.x, m.y); kick(); }
      break;
    case "button":
      if (wasm) { wasm.input_button(m.button, m.down ? 1 : 0); kick(); }
      break;
    case "wheel":
      if (wasm) { wasm.input_wheel(m.delta); kick(); }
      break;
    case "start":
      if (m.display) display = m.display;
      ttyArgs = m.ttyArgs || "";
      try { await boot(QUIET()); } catch (err) { status("Failed to start: " + err.message, "bad"); }
      break;
    case "input":
      if (!wasm) return;
      { const a = copyIn(m.data); wasm.machine_input(a[0], a[1]); wasm.wasm_free(a[0], a[1]); }
      kick();
      break;
    case "reboot":
      if (wasm) { await persist(); reboot(QUIET()); }
      break;
    case "selftest":
      if (wasm) { await persist(); selftest = { text: "" }; reboot("init.test=1 " + QUIET()); }
      break;
    case "reset-disk":
      stop();
      try { await tx("blocks", "readwrite", (s) => s.clear()); } catch { /* ignore */ }
      pendingBlocks.clear();
      await boot(QUIET());
      break;
  }
};
