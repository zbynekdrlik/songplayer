// #415: a web page of a presentation in the operator's hand: its pictures on
// a canvas, the mouse, the finger, the wheel and the keyboard back to it. The
// messages are the server's `api/web_page_view.rs`.
//
// - A picture is confirmed once it is drawn, so on a slow line the next one
//   is the newest, not one that waited.
// - The mouse's moves and the wheel's turns are gathered and sent every
//   50 ms, and only while the line takes them.
// - The mouse button goes down and up in the page as it does here, so a text
//   can be marked and a slider dragged; held, it may leave the page and stays
//   at its edge. The server lets it go when the line is gone.
// - The keyboard goes through a hidden text field: the browser's own layout,
//   dead keys, an IME and a phone's keyboard make the text.
// - What is marked in the page comes from the server and goes to this
//   computer's clipboard by Ctrl+C or `copy`. `navigator.clipboard` is there
//   only over https; the field's own `copy` event works everywhere.
// - What the page asks is shown over its picture (`web_page_ask.rs`). A
//   question is gone with its line; the server says it again after a new one.
//   A file goes to the server first (`web_page_files.rs`), its number is the
//   answer.

const GATHER_MS = 50;
const RETRY_MS = 2000;
// The server says something at least every 2 s.
const SILENT_MS = 8000;
// A finger that moved further scrolls instead of clicking.
const TAP_PX = 10;
// Windows' own double click: its time and about its place. At most a triple.
const [DOUBLE_MS, DOUBLE_PX, MAX_CLICKS] = [500, 4, 3];
const LINE_PX = 40;
// `MAX_BYTES` of the server's `web_host/files.rs`.
const MAX_FILE = 90_000_000;
// `MAX_FILES` of `sp_web::ask`.
const MAX_FILES = 100;
const MAX_TEXT = 1000;
// Kept in the field, so that a phone's Backspace has something to delete.
const FILL = '\u200b';

const KEYS = {
  Enter: 'enter', Tab: 'tab', Backspace: 'backspace', Delete: 'delete', Escape: 'escape', ' ': 'space',
  ArrowLeft: 'left', ArrowUp: 'up', ArrowRight: 'right', ArrowDown: 'down',
  PageUp: 'page_up', PageDown: 'page_down', Home: 'home', End: 'end',
};

export class WebPageView {
  // `clicked`: a person's click opened it, so it takes the hand from another
  // page; following the program or joining again it gets it once it is free.
  // `onState(state, reason)`: the page's state as the server names it,
  // `waiting` (another page is in the hand), `closed` (both with the reason)
  // or `lost` (the line; it is tried again).
  // `onNews(json)`: `News` of `components/web_page_view.rs`.
  constructor(canvas, keys, path, clicked, onState, onNews) {
    this.canvas = canvas;
    this.keys = keys;
    this.path = path;
    this.clicked = clicked;
    this.onState = onState;
    this.onNews = (news) => onNews(JSON.stringify(news));
    this.marked = '';
    this.asked = null;
    this.over = false;
    this.waiting = false;
    this.moved = null;
    this.turned = null;
    this.finger = null;
    // Where the held mouse button is.
    this.held = null;
    this.listeners = new AbortController();
    this._listen();
    this._clear();
    this._connect();
    this.gather = setInterval(() => this._send_gathered(), GATHER_MS);
    this.watch = setInterval(() => {
      if (!this.over && performance.now() - this.heard > SILENT_MS) this._lost();
    }, 1000);
    canvas.closest('.page-view').scrollIntoView({ block: 'nearest' });
  }

  _connect() {
    this.heard = performance.now();
    const scheme = location.protocol === 'https:' ? 'wss://' : 'ws://';
    const ws = new WebSocket(scheme + location.host + this.path + (this.clicked ? '?click=true' : ''));
    this.clicked = false;
    ws.binaryType = 'blob';
    ws.onmessage = (ev) => {
      this.heard = performance.now();
      if (typeof ev.data === 'string') this._told(JSON.parse(ev.data));
      else this._draw(ws, ev.data);
    };
    ws.onclose = () => this._lost();
    this.ws = ws;
  }

  _drop() {
    clearTimeout(this.retry);
    this.held = null;
    if (this.marked) this._mark('', false);
    this._ask_over();
    const ws = this.ws;
    this.ws = null;
    if (!ws) return;
    ws.onmessage = ws.onclose = null;
    // One closed while it connects writes an error to the console.
    if (ws.readyState === WebSocket.CONNECTING) ws.onopen = () => ws.close();
    else ws.close();
  }

  _lost() {
    this._drop();
    if (this.over) return;
    this.onState('lost', '');
    this.heard = performance.now();
    clearTimeout(this.retry);
    this.retry = setTimeout(() => this._connect(), RETRY_MS);
  }

  _told(told) {
    if (told.type === 'closed') {
      this.over = true;
      this._drop();
      this.onState('closed', told.reason);
      return;
    }
    if (told.type === 'marked') return this._mark(told.text, told.cut);
    if (told.type === 'ask' || told.type === 'ask_over') {
      this._ask_over();
      if (told.type === 'ask') {
        this.asked = told.ask;
        this.onNews(told);
      }
      return;
    }
    this.waiting = told.type === 'waiting';
    if (this.waiting) {
      this.onState('waiting', told.reason);
      this.say({ type: 'here' });
      return;
    }
    this.size = [told.width, told.height];
    this.onState(told.state, told.reason || '');
    this.say({ type: 'here' });
  }

  async _draw(ws, blob) {
    try {
      const picture = await createImageBitmap(blob);
      if (this.canvas.width !== picture.width) this.canvas.width = picture.width;
      if (this.canvas.height !== picture.height) this.canvas.height = picture.height;
      this.canvas.getContext('2d').drawImage(picture, 0, 0);
      picture.close();
    } catch (e) {
      // One that cannot be drawn: the one before stays, the next one comes.
      console.info('web page: a picture was passed over:', e.message);
    } finally {
      if (ws === this.ws) this.say({ type: 'shown' });
    }
  }

  _mark(text, cut) {
    this.marked = text;
    this.onNews({ type: 'marked', any: !!text, cut });
  }

  // The marked text into this computer's clipboard, from a person's click.
  async copy() {
    const text = this.marked;
    if (!text) return;
    let done = false;
    if (navigator.clipboard) {
      done = await navigator.clipboard.writeText(text).then(() => true, () => false);
    }
    this.onNews({ type: 'copied', ok: done || this._copy_by_field(text) });
  }

  // The browser copies out of a field only what is selected in it.
  _copy_by_field(text) {
    const { keys } = this;
    const focused = document.activeElement;
    keys.value = text;
    keys.focus({ preventScroll: true });
    keys.select();
    const done = document.execCommand('copy');
    this._clear();
    if (focused !== keys) focused?.focus?.({ preventScroll: true });
    return done;
  }

  say(what) {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify(what));
  }

  // The page's pixel under a pointer; null beside the page, or its nearest
  // one with `edge`.
  _at(ev, edge) {
    if (!this.size) return null;
    const [width, height] = this.size;
    const box = this.canvas.getBoundingClientRect();
    const scale = Math.min(box.width / width, box.height / height);
    let x = Math.floor((ev.clientX - box.left - (box.width - width * scale) / 2) / scale);
    let y = Math.floor((ev.clientY - box.top - (box.height - height * scale) / 2) / scale);
    if (edge) [x, y] = [Math.min(Math.max(x, 0), width - 1), Math.min(Math.max(y, 0), height - 1)];
    return x >= 0 && y >= 0 && x < width && y < height ? { x, y, scale } : null;
  }

  _turn(at, dx, dy) {
    this.turned = { x: at.x, y: at.y, dx: (this.turned?.dx || 0) + dx, dy: (this.turned?.dy || 0) + dy };
  }

  _send_gathered(now) {
    if (!now && this.ws?.bufferedAmount > 0) return;
    if (this.moved) this.say({ type: 'move', ...this.moved });
    this.moved = null;
    const turned = this.turned;
    if (!turned) return;
    const [dx, dy] = [Math.trunc(turned.dx), Math.trunc(turned.dy)];
    this.turned = null;
    if (dx || dy) this.say({ type: 'scroll', x: turned.x, y: turned.y, dx, dy });
  }

  // `detail` of a `click` counts them too, but none comes after the
  // `preventDefault` of `pointerdown`.
  _click(at, ev, type) {
    const last = this.clicks;
    const again =
      last && ev.timeStamp - last.time < DOUBLE_MS && Math.hypot(ev.clientX - last.x, ev.clientY - last.y) < DOUBLE_PX;
    const count = again ? (last.count % MAX_CLICKS) + 1 : 1;
    this.clicks = { x: ev.clientX, y: ev.clientY, time: ev.timeStamp, count };
    this._send_gathered(true);
    this.say({ type, x: at.x, y: at.y, count });
  }

  _release() {
    const at = this.held;
    if (!at) return;
    this.held = null;
    this._send_gathered(true);
    this.say({ type: 'release', x: at.x, y: at.y });
  }

  _listen() {
    const { canvas, keys } = this;
    const on = (el, name, act) =>
      el.addEventListener(name, act, { signal: this.listeners.signal, passive: false });
    on(canvas, 'pointerdown', (ev) => {
      if (ev.button !== 0) return;
      ev.preventDefault();
      const at = this._at(ev);
      if (ev.pointerType === 'touch') {
        this.finger = at && { at, x: ev.clientX, y: ev.clientY, scrolls: false };
        canvas.setPointerCapture(ev.pointerId);
      } else {
        keys.focus({ preventScroll: true });
        if (!at) return;
        this._click(at, ev, 'press');
        this.held = at;
        canvas.setPointerCapture(ev.pointerId);
      }
    });
    // Without it the canvas would take the focus the field just got.
    on(canvas, 'mousedown', (ev) => ev.preventDefault());
    on(canvas, 'pointermove', (ev) => {
      if (ev.pointerType !== 'touch') {
        const at = this._at(ev, !!this.held);
        if (at) this.moved = { x: at.x, y: at.y };
        if (at && this.held) this.held = at;
        return;
      }
      const f = this.finger;
      if (!f) return;
      const [dx, dy] = [ev.clientX - f.x, ev.clientY - f.y];
      if (!f.scrolls && Math.hypot(dx, dy) < TAP_PX) return;
      f.scrolls = true;
      [f.x, f.y] = [ev.clientX, ev.clientY];
      this._turn(f.at, dx / f.at.scale, dy / f.at.scale);
    });
    on(canvas, 'pointerup', (ev) => {
      if (this.finger && !this.finger.scrolls) this._click(this.finger.at, ev, 'click');
      this.finger = null;
      if (ev.pointerType === 'touch' || ev.button !== 0) return;
      if (this.held) this.held = this._at(ev, true);
      this._release();
    });
    on(canvas, 'pointercancel', () => (this.finger = null));
    // Comes after every end of a press, also one the browser took away.
    on(canvas, 'lostpointercapture', () => this._release());
    on(canvas, 'wheel', (ev) => {
      ev.preventDefault();
      const at = this._at(ev);
      const unit = ev.deltaMode === 0 ? 1 : LINE_PX;
      if (at) this._turn(at, -ev.deltaX * unit, -ev.deltaY * unit);
    });
    on(keys, 'keydown', (ev) => {
      if (ev.isComposing || ev.ctrlKey || ev.altKey || ev.metaKey) return;
      const key = KEYS[ev.key];
      if (!key) return;
      ev.preventDefault();
      this.say({ type: 'key', key });
    });
    on(keys, 'input', (ev) => {
      if (ev.isComposing) return;
      if (ev.inputType?.startsWith('deleteContent')) this.say({ type: 'key', key: 'backspace' });
      else this._type(keys.value);
      this._clear();
    });
    on(keys, 'copy', (ev) => {
      if (!this.marked) return;
      ev.preventDefault();
      ev.clipboardData.setData('text/plain', this.marked);
      this.onNews({ type: 'copied', ok: true });
    });
    on(keys, 'compositionend', (ev) => {
      this._type(ev.data);
      this._clear();
    });
  }

  _type(text) {
    const letters = [...text.replaceAll(FILL, '')];
    for (let i = 0; i < letters.length; i += MAX_TEXT) {
      this.say({ type: 'text', text: letters.slice(i, i + MAX_TEXT).join('') });
    }
  }

  _clear() {
    this.keys.value = FILL;
    this.keys.setSelectionRange(1, 1);
  }

  // Nothing is asked, so nothing is sent for it any more.
  _ask_over() {
    this.sending?.abort();
    this.sending = null;
    this.asked = null;
    this.onNews({ type: 'ask_over' });
  }

  // Let the person choose files for question `ask`, in the browser's own
  // window. It can stay open longer than the question and the view, so its
  // field is no part of the page.
  choose(ask, many, accept) {
    const input = (this.chooser = document.createElement('input'));
    Object.assign(input, { type: 'file', multiple: many, accept });
    input.addEventListener('change', () => this._give_files(ask, [...input.files]), { signal: this.listeners.signal });
    input.click();
  }

  async _give_files(ask, files) {
    if (!files.length) return;
    if (ask !== this.asked) return this.onNews({ type: 'late' });
    this.sending?.abort();
    const sending = (this.sending = new AbortController());
    const tell = (text, sends) => sending.signal.aborted || this.onNews({ type: 'files', text, sends });
    const big = files.find((f) => f.size > MAX_FILE);
    if (files.length > MAX_FILES) return tell(`Naraz sa dá poslať najviac ${MAX_FILES} súborov.`, false);
    if (big) return tell(`Súbor „${big.name}“ je väčší ako 90 MB.`, false);
    const numbers = [];
    for (const [i, file] of files.entries()) {
      tell(files.length > 1 ? `Posiela sa ${i + 1}. z ${files.length} súborov…` : 'Súbor sa posiela…', true);
      const path = `${this.path.replace(/view\.ws$/, 'files')}?ask=${ask}&name=${encodeURIComponent(file.name)}`;
      let why = 'Súbor sa nepodarilo poslať.';
      try {
        const got = await fetch(path, { method: 'POST', body: file, signal: sending.signal });
        const said = got.headers.get('content-type') || '';
        if (got.ok) {
          numbers.push((await got.json()).file);
          continue;
        }
        if (said.startsWith('text/plain')) why = await got.text();
      } catch (e) {
        console.info('web page: a file was not sent:', e.message);
      }
      return tell(why, false);
    }
    if (!sending.signal.aborted) this.answer(ask, JSON.stringify({ files: numbers }));
  }

  // `answer`: JSON, `Given` of the server. The keyboard goes back to the page.
  answer(ask, answer) {
    this.say({ type: 'answer', ask, answer: JSON.parse(answer) });
    this._ask_over();
    this.keys.focus({ preventScroll: true });
  }

  back() {
    this.say({ type: 'back' });
  }

  reload() {
    this.say({ type: 'reload' });
  }

  // After `closed`, or while it waits: the page into this hand now.
  open() {
    if (!this.over && !this.waiting) return;
    this.over = this.waiting = false;
    this._drop();
    this.clicked = true;
    this._connect();
  }

  fullscreen() {
    this.canvas.parentElement.requestFullscreen?.().catch(() => {});
  }

  destroy() {
    this.over = true;
    this.onNews = () => {}; // its hearer is being taken down
    this.listeners.abort();
    clearInterval(this.gather);
    clearInterval(this.watch);
    clearTimeout(this.retry);
    this._drop();
  }
}
