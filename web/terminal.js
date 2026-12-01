// A VT100/xterm-style terminal for the Rux32 console, without
// dependencies: a screen grid with scrollback, colors and attributes
// (SGR, 16/256/true color), cursor addressing, erase/insert/delete,
// scroll regions, the alternate screen, and save/restore cursor. Enough
// for the shell's line editor and full-screen programs (vi, less, top).
"use strict";

const DEFAULT = 256; // "default color" marker in the attribute fields
const BOLD = 1, DIM = 2, ITALIC = 4, UNDERLINE = 8, REVERSE = 16;

function mkAttr(fg, bg, flags) { return fg | (bg << 9) | (flags << 18); }
const ATTR0 = mkAttr(DEFAULT, DEFAULT, 0);

const BASE16 = [
  "#0d1117", "#ff7b72", "#3fb950", "#d29922", "#58a6ff", "#bc8cff", "#39c5cf", "#b1bac4",
  "#6e7681", "#ffa198", "#56d364", "#e3b341", "#79c0ff", "#d2a8ff", "#56d4dd", "#ffffff",
];

function color256(n) {
  if (n < 16) return BASE16[n];
  if (n < 232) {
    n -= 16;
    const v = [0, 95, 135, 175, 215, 255];
    return `rgb(${v[Math.floor(n / 36)]},${v[Math.floor(n / 6) % 6]},${v[n % 6]})`;
  }
  const g = 8 + (n - 232) * 10;
  return `rgb(${g},${g},${g})`;
}

class MiniTerminal {
  constructor(el, { scrollback = 3000 } = {}) {
    this.el = el;
    this.scrollbackMax = scrollback;
    this.decoder = new TextDecoder();
    this.text = ""; // plain-text log (for tests)
    this.history = document.createElement("div");
    this.history.className = "history";
    this.screen = document.createElement("div");
    this.screen.className = "screen";
    el.textContent = "";
    el.append(this.history, this.screen);
    this.rgb = new Map(); // true colors: attribute fg/bg index >= 512 -> css
    const [rows, cols] = this.measure();
    this.resize(rows, cols);
    this.reset();
  }

  /** Rows and columns that fit the element. */
  measure() {
    // Measure with a real row so line height matches the rendered rows.
    const row = document.createElement("div");
    row.className = "row";
    row.style.visibility = "hidden";
    const probe = document.createElement("span");
    probe.textContent = "M".repeat(10);
    row.appendChild(probe);
    this.screen.appendChild(row);
    const cw = probe.getBoundingClientRect().width / 10 || 8;
    const ch = row.getBoundingClientRect().height || 18;
    row.remove();
    this.cellW = cw;
    this.cellH = ch;
    const style = getComputedStyle(this.el);
    const w = this.el.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
    const h = this.el.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
    const cols = Math.max(20, Math.min(250, Math.floor(w / cw)));
    const rows = Math.max(8, Math.min(120, Math.floor(h / ch)));
    return [rows, cols];
  }

  emptyRow() {
    return { ch: new Array(this.cols).fill(" "), at: new Array(this.cols).fill(ATTR0) };
  }

  resize(rows, cols) {
    this.rows = rows;
    this.cols = cols;
    this.lines = [];
    for (let i = 0; i < rows; i++) this.lines.push(this.emptyRow());
    this.screen.textContent = "";
    this.rowEls = [];
    for (let i = 0; i < rows; i++) {
      const d = document.createElement("div");
      d.className = "row";
      this.screen.appendChild(d);
      this.rowEls.push(d);
    }
    this.dirty = new Set(this.lines.keys());
  }

  reset() {
    this.cx = 0;
    this.cy = 0;
    this.attr = ATTR0;
    this.wrapPending = false;
    this.top = 0;
    this.bottom = this.rows - 1;
    this.saved = { cx: 0, cy: 0, attr: ATTR0 };
    this.alt = null; // saved main screen while the alternate one is shown
    this.cursorVisible = true;
    this.autowrap = true;
    this.state = 0; // 0 text, 1 ESC, 2 CSI, 3 OSC, 4 ESC charset
    this.params = "";
    for (let i = 0; i < this.rows; i++) this.lines[i] = this.emptyRow();
    this.dirtyAll();
  }

  dirtyAll() {
    for (let i = 0; i < this.rows; i++) this.dirty.add(i);
    this.schedule();
  }

  write(bytes) {
    const s = typeof bytes === "string" ? bytes : this.decoder.decode(bytes, { stream: true });
    this.text += s;
    if (this.text.length > 200000) this.text = this.text.slice(-100000);
    for (const ch of s) this.put(ch);
    this.schedule();
  }

  put(ch) {
    switch (this.state) {
      case 1: return this.escape(ch);
      case 2:
        if (ch >= "@" && ch <= "~") {
          this.state = 0;
          this.csi(this.params, ch);
        } else if (this.params.length < 64) {
          this.params += ch;
        } else {
          this.state = 0;
        }
        return;
      case 3:
        if (ch === "\x07") this.state = 0;
        else if (ch === "\x1b") this.state = 1; // ESC \ ends it too
        return;
      case 4:
        this.state = 0;
        return;
    }
    switch (ch) {
      case "\x1b": this.state = 1; return;
      case "\r": this.cx = 0; this.wrapPending = false; return;
      case "\n": case "\x0b": case "\x0c": this.lineFeed(); return;
      case "\b": if (this.cx > 0) this.cx--; this.wrapPending = false; this.dirty.add(this.cy); return;
      case "\x07": return;
      case "\t": this.cx = Math.min(this.cols - 1, (this.cx + 8) & ~7); this.dirty.add(this.cy); return;
    }
    if (ch < " ") return;
    if (this.wrapPending) {
      this.cx = 0;
      this.lineFeed();
      this.wrapPending = false;
    }
    const row = this.lines[this.cy];
    row.ch[this.cx] = ch;
    row.at[this.cx] = this.attr;
    this.dirty.add(this.cy);
    if (this.cx === this.cols - 1) {
      if (this.autowrap) this.wrapPending = true;
    } else {
      this.cx++;
    }
  }

  escape(ch) {
    this.state = 0;
    switch (ch) {
      case "[": this.state = 2; this.params = ""; break;
      case "]": this.state = 3; break;
      case "(": case ")": case "*": case "+": this.state = 4; break;
      case "7": this.saveCursor(); break;
      case "8": this.restoreCursor(); break;
      case "c": this.reset(); break;
      case "D": this.lineFeed(); break;
      case "E": this.cx = 0; this.lineFeed(); break;
      case "M": this.reverseIndex(); break;
      case "\\": break;
      default: break;
    }
  }

  saveCursor() { this.saved = { cx: this.cx, cy: this.cy, attr: this.attr }; }
  restoreCursor() {
    this.cx = this.saved.cx; this.cy = this.saved.cy; this.attr = this.saved.attr;
    this.wrapPending = false;
    this.dirty.add(this.cy);
  }

  lineFeed() {
    this.dirty.add(this.cy);
    if (this.cy === this.bottom) this.scrollUp(1);
    else if (this.cy < this.rows - 1) this.cy++;
    this.dirty.add(this.cy);
  }

  reverseIndex() {
    if (this.cy === this.top) this.scrollDown(1);
    else if (this.cy > 0) this.cy--;
    this.dirty.add(this.cy);
  }

  scrollUp(n) {
    for (let k = 0; k < n; k++) {
      const gone = this.lines.splice(this.top, 1)[0];
      if (this.top === 0 && !this.alt) this.pushHistory(gone);
      this.lines.splice(this.bottom, 0, this.blankFill());
    }
    for (let i = this.top; i <= this.bottom; i++) this.dirty.add(i);
  }

  scrollDown(n) {
    for (let k = 0; k < n; k++) {
      this.lines.splice(this.bottom, 1);
      this.lines.splice(this.top, 0, this.blankFill());
    }
    for (let i = this.top; i <= this.bottom; i++) this.dirty.add(i);
  }

  /** A blank row in the current background color. */
  blankFill() {
    const bg = (this.attr >> 9) & 0x1ff;
    const a = mkAttr(DEFAULT, bg, 0);
    return { ch: new Array(this.cols).fill(" "), at: new Array(this.cols).fill(a) };
  }

  pushHistory(row) {
    const d = document.createElement("div");
    d.className = "row";
    d.innerHTML = this.rowHtml(row, -1);
    this.history.appendChild(d);
    while (this.history.childElementCount > this.scrollbackMax) this.history.firstChild.remove();
  }

  clearCells(y, from, to) {
    const row = this.lines[y];
    const bg = (this.attr >> 9) & 0x1ff;
    const a = mkAttr(DEFAULT, bg, 0);
    for (let x = Math.max(0, from); x < Math.min(this.cols, to); x++) {
      row.ch[x] = " ";
      row.at[x] = a;
    }
    this.dirty.add(y);
  }

  csi(p, final) {
    const priv = p.startsWith("?");
    if (priv || p.startsWith(">") || p.startsWith("=")) p = p.slice(1);
    const args = p.split(";").map((x) => (x === "" ? NaN : parseInt(x, 10)));
    const n = (i, d = 1) => (isNaN(args[i]) || args[i] === 0 ? d : args[i]);
    this.wrapPending = false;
    this.dirty.add(this.cy);
    switch (final) {
      case "A": this.cy = Math.max(this.cy < this.top ? 0 : this.top, this.cy - n(0)); break;
      case "B": case "e": this.cy = Math.min(this.cy > this.bottom ? this.rows - 1 : this.bottom, this.cy + n(0)); break;
      case "C": case "a": this.cx = Math.min(this.cols - 1, this.cx + n(0)); break;
      case "D": this.cx = Math.max(0, this.cx - n(0)); break;
      case "E": this.cx = 0; this.cy = Math.min(this.bottom, this.cy + n(0)); break;
      case "F": this.cx = 0; this.cy = Math.max(this.top, this.cy - n(0)); break;
      case "G": case "`": this.cx = Math.min(this.cols - 1, n(0) - 1); break;
      case "d": this.cy = Math.min(this.rows - 1, n(0) - 1); break;
      case "H": case "f":
        this.cy = Math.min(this.rows - 1, n(0) - 1);
        this.cx = Math.min(this.cols - 1, n(1) - 1);
        break;
      case "J": {
        const m = isNaN(args[0]) ? 0 : args[0];
        if (m === 0) {
          this.clearCells(this.cy, this.cx, this.cols);
          for (let y = this.cy + 1; y < this.rows; y++) this.clearCells(y, 0, this.cols);
        } else if (m === 1) {
          this.clearCells(this.cy, 0, this.cx + 1);
          for (let y = 0; y < this.cy; y++) this.clearCells(y, 0, this.cols);
        } else {
          for (let y = 0; y < this.rows; y++) this.clearCells(y, 0, this.cols);
        }
        break;
      }
      case "K": {
        const m = isNaN(args[0]) ? 0 : args[0];
        if (m === 0) this.clearCells(this.cy, this.cx, this.cols);
        else if (m === 1) this.clearCells(this.cy, 0, this.cx + 1);
        else this.clearCells(this.cy, 0, this.cols);
        break;
      }
      case "X": this.clearCells(this.cy, this.cx, this.cx + n(0)); break;
      case "L": case "M": {
        if (this.cy < this.top || this.cy > this.bottom) break;
        const savedTop = this.top;
        this.top = this.cy;
        if (final === "L") this.scrollDown(Math.min(n(0), this.bottom - this.cy + 1));
        else this.scrollUp(Math.min(n(0), this.bottom - this.cy + 1));
        this.top = savedTop;
        this.cx = 0;
        break;
      }
      case "P": case "@": {
        const row = this.lines[this.cy];
        const k = Math.min(n(0), this.cols - this.cx);
        const a = mkAttr(DEFAULT, (this.attr >> 9) & 0x1ff, 0);
        if (final === "P") {
          row.ch.splice(this.cx, k); row.at.splice(this.cx, k);
          for (let i = 0; i < k; i++) { row.ch.push(" "); row.at.push(a); }
        } else {
          for (let i = 0; i < k; i++) { row.ch.splice(this.cx, 0, " "); row.at.splice(this.cx, 0, a); }
          row.ch.length = this.cols; row.at.length = this.cols;
        }
        break;
      }
      case "S": this.scrollUp(n(0)); break;
      case "T": this.scrollDown(n(0)); break;
      case "r": {
        const t = n(0) - 1;
        const b = isNaN(args[1]) ? this.rows - 1 : args[1] - 1;
        if (t < b && b < this.rows) { this.top = t; this.bottom = b; }
        this.cx = 0; this.cy = 0;
        break;
      }
      case "s": this.saveCursor(); break;
      case "u": this.restoreCursor(); break;
      case "m": this.sgr(args); break;
      case "h": case "l": {
        const on = final === "h";
        if (!priv) break;
        for (const a of args) {
          if (a === 25) { this.cursorVisible = on; this.dirty.add(this.cy); }
          else if (a === 7) this.autowrap = on;
          else if (a === 1049 || a === 47 || a === 1047) this.altScreen(on);
        }
        break;
      }
      default: break; // unsupported sequences are ignored
    }
    this.dirty.add(this.cy);
  }

  altScreen(on) {
    if (on && !this.alt) {
      this.saveCursor();
      this.alt = { lines: this.lines, saved: this.saved };
      this.lines = [];
      for (let i = 0; i < this.rows; i++) this.lines.push(this.emptyRow());
      this.top = 0; this.bottom = this.rows - 1;
    } else if (!on && this.alt) {
      this.lines = this.alt.lines;
      this.saved = this.alt.saved;
      this.alt = null;
      this.top = 0; this.bottom = this.rows - 1;
      this.restoreCursor();
    }
    this.dirtyAll();
  }

  sgr(args) {
    let fg = this.attr & 0x1ff, bg = (this.attr >> 9) & 0x1ff, fl = this.attr >>> 18;
    if (args.length === 0) args = [0];
    for (let i = 0; i < args.length; i++) {
      const a = isNaN(args[i]) ? 0 : args[i];
      if (a === 0) { fg = DEFAULT; bg = DEFAULT; fl = 0; }
      else if (a === 1) fl |= BOLD;
      else if (a === 2) fl |= DIM;
      else if (a === 3) fl |= ITALIC;
      else if (a === 4) fl |= UNDERLINE;
      else if (a === 7) fl |= REVERSE;
      else if (a === 22) fl &= ~(BOLD | DIM);
      else if (a === 23) fl &= ~ITALIC;
      else if (a === 24) fl &= ~UNDERLINE;
      else if (a === 27) fl &= ~REVERSE;
      else if (a >= 30 && a <= 37) fg = a - 30;
      else if (a === 39) fg = DEFAULT;
      else if (a >= 40 && a <= 47) bg = a - 40;
      else if (a === 49) bg = DEFAULT;
      else if (a >= 90 && a <= 97) fg = a - 90 + 8;
      else if (a >= 100 && a <= 107) bg = a - 100 + 8;
      else if ((a === 38 || a === 48) && args[i + 1] === 5) {
        const c = args[i + 2] & 255;
        if (a === 38) fg = c; else bg = c;
        i += 2;
      } else if ((a === 38 || a === 48) && args[i + 1] === 2) {
        // True color: approximate with the 6x6x6 cube.
        const q = (v) => Math.max(0, Math.min(5, Math.round(((v | 0) - 35) / 40)));
        const c = 16 + 36 * q(args[i + 2]) + 6 * q(args[i + 3]) + q(args[i + 4]);
        if (a === 38) fg = c; else bg = c;
        i += 4;
      }
    }
    this.attr = mkAttr(fg, bg, fl);
  }

  // ---- rendering ----

  schedule() {
    if (this.pending) return;
    this.pending = true;
    requestAnimationFrame(() => this.render());
  }

  rowHtml(row, cursorX) {
    let html = "";
    let i = 0;
    const esc = (c) => (c === "&" ? "&amp;" : c === "<" ? "&lt;" : c === ">" ? "&gt;" : c);
    while (i < this.cols && i < row.ch.length) {
      const a = row.at[i];
      let j = i;
      let text = "";
      while (j < row.ch.length && row.at[j] === a && j !== cursorX) {
        text += esc(row.ch[j]);
        j++;
      }
      if (j === i) {
        // the cursor cell
        html += `<span class="cursor${this.cursorVisible ? "" : " hidden"}"${this.style(a)}>${esc(row.ch[i])}</span>`;
        i++;
        continue;
      }
      html += a === ATTR0 ? text : `<span${this.style(a)}>${text}</span>`;
      i = j;
    }
    return html;
  }

  style(a) {
    if (a === ATTR0) return "";
    let fg = a & 0x1ff, bg = (a >> 9) & 0x1ff;
    const fl = a >>> 18;
    if (fl & REVERSE) {
      const t = fg; fg = bg; bg = t;
      if (fg === DEFAULT) fg = -1;
      if (bg === DEFAULT) bg = -2;
    }
    let s = "";
    if (fg === -1) s += "color:var(--term-bg);";
    else if (fg !== DEFAULT) s += `color:${color256(fg < 8 && fl & BOLD ? fg + 8 : fg)};`;
    if (bg === -2) s += "background:var(--term-fg);";
    else if (bg !== DEFAULT) s += `background:${color256(bg)};`;
    if (fl & BOLD) s += "font-weight:bold;";
    if (fl & DIM) s += "opacity:.7;";
    if (fl & ITALIC) s += "font-style:italic;";
    if (fl & UNDERLINE) s += "text-decoration:underline;";
    return s ? ` style="${s}"` : "";
  }

  render() {
    this.pending = false;
    const atBottom = this.el.scrollTop + this.el.clientHeight >= this.el.scrollHeight - this.cellH * 2;
    if (this.lastCursor !== undefined) this.dirty.add(this.lastCursor);
    this.dirty.add(this.cy);
    for (const y of this.dirty) {
      if (y < 0 || y >= this.rows) continue;
      this.rowEls[y].innerHTML = this.rowHtml(this.lines[y], y === this.cy ? this.cx : -1);
    }
    this.dirty.clear();
    this.lastCursor = this.cy;
    if (atBottom) this.el.scrollTop = this.el.scrollHeight;
  }
}

window.MiniTerminal = MiniTerminal;
