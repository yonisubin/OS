// A small VT100-style terminal for the Rux32 console: text, CR/LF,
// backspace, tabs, and the escape sequences Rux32 programs use (cursor
// movement, erase line/screen). No dependencies.
"use strict";

class MiniTerminal {
  constructor(el, { cols = 200, scrollback = 3000 } = {}) {
    this.el = el;
    this.cols = cols;
    this.scrollback = scrollback;
    this.lines = [[]];
    this.row = 0;
    this.col = 0;
    this.esc = null; // pending escape sequence
    this.decoder = new TextDecoder();
    this.dirty = false;
    this.lineEls = [];
    this.text = ""; // plain-text log (for tests)
  }

  write(bytes) {
    const s = typeof bytes === "string" ? bytes : this.decoder.decode(bytes, { stream: true });
    this.text += s;
    if (this.text.length > 200000) this.text = this.text.slice(-100000);
    for (const ch of s) this.put(ch);
    this.schedule();
  }

  put(ch) {
    if (this.esc !== null) {
      this.esc += ch;
      if (this.esc === "[") return;
      if (this.esc.length === 1 && this.esc !== "[") { this.esc = null; return; }
      if (/[@-~]/.test(ch)) { this.csi(this.esc); this.esc = null; }
      else if (this.esc.length > 32) this.esc = null;
      return;
    }
    const line = this.lines[this.row];
    switch (ch) {
      case "\x1b": this.esc = ""; return;
      case "\r": this.col = 0; return;
      case "\n": this.newline(); return;
      case "\b": if (this.col > 0) this.col--; return;
      case "\x07": return;
      case "\t": this.col = Math.min(this.cols - 1, (this.col + 8) & ~7); return;
    }
    if (ch < " ") return;
    if (this.col >= this.cols) { this.newline(); this.col = 0; }
    const l = this.lines[this.row];
    while (l.length < this.col) l.push(" ");
    l[this.col] = ch;
    this.col++;
    void line;
  }

  newline() {
    this.row++;
    if (this.row >= this.lines.length) this.lines.push([]);
    if (this.lines.length > this.scrollback) {
      const drop = this.lines.length - this.scrollback;
      this.lines.splice(0, drop);
      this.row -= drop;
      this.lineEls.forEach((e) => e.remove());
      this.lineEls = [];
      this.el.textContent = "";
    }
  }

  csi(seq) {
    const final = seq[seq.length - 1];
    const params = seq.slice(1, -1).split(";").map((p) => parseInt(p, 10));
    const n = isNaN(params[0]) ? 1 : params[0];
    const l = this.lines[this.row];
    switch (final) {
      case "A": this.row = Math.max(0, this.row - n); break;
      case "B": this.row = Math.min(this.lines.length - 1, this.row + n); break;
      case "C": this.col += n; break;
      case "D": this.col = Math.max(0, this.col - n); break;
      case "K": l.length = Math.min(l.length, this.col); break;
      case "H": case "f":
        if (isNaN(params[0]) || params[0] <= 1) { this.col = isNaN(params[1]) ? 0 : params[1] - 1; }
        break;
      case "J":
        if (n === 2 || seq === "[2J") { this.lines = [[]]; this.row = 0; this.col = 0; this.clearDom(); }
        break;
      default: break; // colors etc. are ignored
    }
  }

  clearDom() {
    this.lineEls.forEach((e) => e.remove());
    this.lineEls = [];
  }

  schedule() {
    if (this.dirty) return;
    this.dirty = true;
    requestAnimationFrame(() => this.render());
  }

  render() {
    this.dirty = false;
    const atBottom = this.el.scrollTop + this.el.clientHeight >= this.el.scrollHeight - 24;
    while (this.lineEls.length < this.lines.length) {
      const d = document.createElement("div");
      d.className = "line";
      this.el.appendChild(d);
      this.lineEls.push(d);
    }
    // Only the last screenful can change; re-render it.
    const from = Math.max(0, this.lines.length - 60);
    for (let i = from; i < this.lines.length; i++) {
      const chars = this.lines[i];
      const d = this.lineEls[i];
      if (i === this.row) {
        const before = chars.slice(0, this.col).join("");
        const at = chars[this.col] ?? " ";
        const after = chars.slice(this.col + 1).join("");
        d.textContent = "";
        d.append(before);
        const c = document.createElement("span");
        c.className = "cursor";
        c.textContent = at;
        d.append(c, after);
      } else {
        d.textContent = chars.join("");
      }
    }
    if (atBottom) this.el.scrollTop = this.el.scrollHeight;
  }
}

window.MiniTerminal = MiniTerminal;
