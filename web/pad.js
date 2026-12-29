/** Drawing by hand: on a blank sheet, or on top of a typed note. A stroke is a list of points, each across, down and
 * the width of the line there. `src/pad.rs` draws the same strokes for files and pictures. */

const SVG = "http://www.w3.org/2000/svg";
const COLORS = {
  pen: ["#1f1b1b", "#1d4fa8", "#b3261e", "#1e7a46", "#c46200", "#7a3fa0"],
  marker: ["#ffd400", "#6fdc6f", "#ff86bb", "#5cc4ff", "#ff9d3d", "#c39bff"],
};
/** For a sheet with a width of 1000. */
const SIZES = { pen: [2.5, 4.5, 9], marker: [16, 28, 44] };
const SEE_THROUGH = 0.35;
export const PAPERS = ["ruled", "plain", "grid", "dots"];
export const NOTE_WIDTH = 520;
const NOTE_HEIGHT = 735;

const near = (v) => Math.round(v * 10) / 10;

// ---------- strokes ----------

/** Round corners between the few points that a fast hand gives. */
function smooth(raw) {
  if (raw.length < 3) return raw;
  const out = [raw[0]];
  let from = raw[0];
  for (let i = 1; i < raw.length - 1; i++) {
    const over = raw[i];
    const to = i === raw.length - 2 ? raw[i + 1] : [0, 1, 2].map((k) => (over[k] + raw[i + 1][k]) / 2);
    const steps = Math.min(12, Math.max(1, Math.ceil(Math.hypot(to[0] - from[0], to[1] - from[1]) / 3)));
    for (let s = 1; s <= steps; s++) {
      const a = s / steps, b = 1 - a;
      out.push([0, 1].map((k) => b * b * from[k] + 2 * a * b * over[k] + a * a * to[k]).concat(from[2] + (to[2] - from[2]) * a));
    }
    from = to;
  }
  return out;
}

/** Leave out points that nobody would miss. */
function fewer(points, most) {
  const keep = new Set([0, points.length - 1]);
  const work = [[0, points.length - 1]];
  while (work.length) {
    const [a, b] = work.pop();
    const [p, q] = [points[a], points[b]];
    const way = [0, 1, 2].map((k) => q[k] - p[k]);
    const long = way.reduce((sum, v) => sum + v * v, 0);
    let far = most, at = 0;
    for (let i = a + 1; i < b; i++) {
      const o = [0, 1, 2].map((k) => points[i][k] - p[k]);
      const along = long ? Math.max(0, Math.min(1, o.reduce((sum, v, k) => sum + v * way[k], 0) / long)) : 0;
      const off = Math.hypot(...o.map((v, k) => v - along * way[k]));
      if (off > far) [far, at] = [off, i];
    }
    if (at) {
      keep.add(at);
      work.push([a, at], [at, b]);
    }
  }
  return points.filter((_, i) => keep.has(i));
}

/** Lines of the same width: the width, and the points. */
function* runs(points) {
  if (points.length === 1) yield [points[0][2], [points[0], [points[0][0] + 0.1, points[0][1]]]];
  let from = 0;
  for (let n = 1; n < points.length; n++) {
    if (n + 1 < points.length && points[n + 1][2] === points[n][2]) continue;
    yield [points[n][2], points.slice(from, n + 1)];
    from = n;
  }
}

const known = new WeakMap();
/** What drawing a stroke needs, worked out once. */
function shape(stroke) {
  let found = known.get(stroke);
  if (!found) {
    const wide = Math.max(...stroke.points.map((p) => p[2])) / 2;
    const xs = stroke.points.map((p) => p[0]), ys = stroke.points.map((p) => p[1]);
    const least = (list) => list.reduce((a, b) => Math.min(a, b)), most = (list) => list.reduce((a, b) => Math.max(a, b));
    found = {
      box: [least(xs) - wide, least(ys) - wide, most(xs) + wide, most(ys) + wide],
      lines: [...runs(stroke.points)].map(([width, points]) => {
        const path = new Path2D();
        points.forEach((p, i) => (i ? path.lineTo(p[0], p[1]) : path.moveTo(p[0], p[1])));
        return [width, path];
      }),
    };
    known.set(stroke, found);
  }
  return found;
}

function paint(context, stroke) {
  context.lineCap = context.lineJoin = "round";
  context.strokeStyle = stroke.color;
  context.globalAlpha = stroke.tool === "marker" ? SEE_THROUGH : 1;
  for (const [width, path] of shape(stroke).lines) {
    context.lineWidth = width;
    context.stroke(path);
  }
  context.globalAlpha = 1;
}

/** Whether a line between two points comes as close as `reach` to a stroke. */
function touches(stroke, a, b, reach) {
  const { box } = shape(stroke);
  if (Math.max(a[0], b[0]) + reach < box[0] || Math.min(a[0], b[0]) - reach > box[2] || Math.max(a[1], b[1]) + reach < box[1] || Math.min(a[1], b[1]) - reach > box[3]) return false;
  const off = (p, q, r) => {
    const [x, y] = [r[0] - q[0], r[1] - q[1]];
    const along = Math.max(0, Math.min(1, ((p[0] - q[0]) * x + (p[1] - q[1]) * y) / (x * x + y * y || 1)));
    return Math.hypot(p[0] - q[0] - along * x, p[1] - q[1] - along * y);
  };
  const side = (p, q, r) => Math.sign((q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]));
  const list = stroke.points;
  return list.some((p, i) => {
    const q = list[i + 1] ?? p;
    const far = reach + p[2] / 2;
    return off(p, a, b) < far || off(a, p, q) < far || off(b, p, q) < far || (side(a, b, p) * side(a, b, q) < 0 && side(p, q, a) * side(p, q, b) < 0);
  });
}

// ---------- the pad ----------

/** A screen to draw on. `ground` is what lies under the drawing, if there is something. Heights count from the top of the sheet. */
export function pad({ h, t, icon, title, width, height, paper = "plain", choosePaper = false, ground, strokes = [], onDraw, onClose, buttons }) {
  const unit = width / 1000;
  const first = strokes;
  const firstPaper = paper;
  let past = [], future = [];
  let tool = "pen";
  const chosen = { pen: { color: 0, size: 1 }, marker: { color: 0, size: 1 } };
  let finger = localStorage.getItem("finger") !== "0";
  let z = 0, x = 0, y = 0; // The size of a unit on the screen, and where the sheet starts.
  let live = null; // The stroke that is being drawn.
  let rubber = null; // Where the eraser was last.

  const sheet = h("div", { class: "pad-sheet" }, ground);
  sheet.style.width = `${width}px`;
  sheet.style.height = `${height}px`;
  const [base, top] = [0, 1].map(() => h("canvas", {}));
  const stage = h("div", { class: "pad-stage", role: "img", "aria-label": t("pad_area") }, sheet, base, top);

  function on(canvas) {
    const context = canvas.getContext("2d");
    const dots = devicePixelRatio || 1;
    context.setTransform(1, 0, 0, 1, 0, 0);
    context.clearRect(0, 0, canvas.width, canvas.height);
    context.setTransform(dots * z, 0, 0, dots * z, dots * x, dots * y);
    context.beginPath();
    context.rect(0, 0, width, height);
    return context;
  }
  const clipped = (canvas, draw) => {
    const context = on(canvas);
    context.save();
    context.clip();
    draw(context);
    context.restore();
  };
  function drawRules(context) {
    if (paper === "plain") return;
    const step = width / (paper === "ruled" ? 25 : 40);
    context.fillStyle = "#d6cebe";
    for (let row = step * (paper === "ruled" ? 2 : 1); row < height - 1; row += step) {
      if (paper !== "dots") context.fillRect(0, row - 0.5, width, 1);
      else for (let column = step; column < width - 1; column += step) context.fillRect(column - 1.3, row - 1.3, 2.6, 2.6);
    }
    if (paper === "grid") for (let column = step; column < width - 1; column += step) context.fillRect(column - 0.5, 0, 1, height);
  }
  function drawAll() {
    if (!z) return;
    sheet.style.transform = `translate(${x}px, ${y}px) scale(${z})`;
    const [upper, lower] = [-y / z, (stage.clientHeight - y) / z];
    clipped(base, (context) => {
      drawRules(context);
      for (const stroke of strokes) {
        const { box } = shape(stroke);
        if (box[3] >= upper && box[1] <= lower) paint(context, stroke);
      }
    });
    drawLive();
  }
  const drawLive = () => clipped(top, (context) => { if (live) paint(context, finished(live)); });
  let waiting = 0, all = false;
  const soon = (everything) => {
    all ||= everything;
    waiting ||= requestAnimationFrame(() => {
      waiting = 0;
      (all ? drawAll : drawLive)();
      all = false;
    });
  };

  /** Keep the sheet on the screen. */
  function place(nx, ny, nz = z) {
    z = nz;
    const inside = (at, room, size) => (size <= room - 16 ? (room - size) / 2 : Math.min(8, Math.max(room - 8 - size, at)));
    x = inside(nx, stage.clientWidth, width * z);
    y = height * z <= stage.clientHeight - 16 ? 8 : inside(ny, stage.clientHeight, height * z);
    soon(true);
  }
  function zoom(by, px = stage.clientWidth / 2, py = stage.clientHeight / 2) {
    const nz = Math.max(Math.min(0.4, fitting()), Math.min(8, z * by));
    place(px - ((px - x) / z) * nz, py - ((py - y) / z) * nz, nz);
  }
  const fitting = () => Math.min((stage.clientWidth - 16) / width, 1.15 / unit ** 0.4);
  new ResizeObserver(() => {
    if (!stage.clientWidth) return;
    const dots = devicePixelRatio || 1;
    for (const canvas of [base, top]) {
      canvas.width = Math.round(stage.clientWidth * dots);
      canvas.height = Math.round(stage.clientHeight * dots);
    }
    if (z) place(x, y);
    else place(0, 8, fitting());
    drawAll();
  }).observe(stage);

  // ---- changes ----
  function change(next) {
    past.push(strokes);
    if (past.length > 300) past.shift();
    future = [];
    strokes = next;
    drawTools();
    onDraw?.();
  }
  const step = (from, to) => {
    if (!from.length || live) return;
    to.push(strokes);
    strokes = from.pop();
    drawTools();
    soon(true);
    onDraw?.();
  };
  const undo = () => step(past, future), redo = () => step(future, past);

  // ---- pen, mouse and fingers ----
  const at = (e) => {
    const box = stage.getBoundingClientRect();
    return [e.clientX - box.left, e.clientY - box.top];
  };
  const spot = (e) => { const [px, py] = at(e); return [(px - x) / z, (py - y) / z]; };
  const finished = ({ raw, tool: kind, color }) => ({ tool: kind, color, points: fewer(smooth(raw), 0.12 * unit).map((p) => [near(p[0]), near(p[1]), Math.max(0.25, Math.round(p[2] * 4) / 4)]) });
  function extend(e) {
    const size = SIZES[live.tool][chosen[live.tool].size] * unit;
    const wide = live.tool === "pen" && e.pointerType === "pen" && e.pressure > 0 ? size * (0.4 + 1.2 * e.pressure) : size;
    const [px, py] = spot(e);
    const last = live.raw.at(-1);
    if (last && Math.hypot(px - last[0], py - last[1]) < 0.8 / z) return;
    live.raw.push([px, py, last ? last[2] * 0.6 + wide * 0.4 : wide]);
  }
  function erase(e) {
    const here = spot(e);
    const left = strokes.filter((s) => !touches(s, rubber.at, here, 7 / z));
    rubber.at = here;
    if (left.length === strokes.length) return;
    // One move of the eraser is one step to undo.
    if (rubber.done) strokes = left;
    else change(left);
    rubber.done = true;
    soon(true);
  }
  function start(e) {
    const [px, py] = spot(e);
    if (px < 0 || py < 0 || px > width || py > height) return;
    if (tool === "eraser" || e.buttons & 32) {
      rubber = { id: e.pointerId, at: [px, py], done: false };
      erase(e);
      return;
    }
    live = { id: e.pointerId, tool, color: COLORS[tool][chosen[tool].color], raw: [], touch: e.pointerType === "touch" };
    extend(e);
    soon(false);
  }
  function finish() {
    if (live) {
      const stroke = finished(live);
      live = null;
      change([...strokes, stroke]);
      clippedOnto(stroke);
      soon(false);
    }
    rubber = null;
  }
  /** Add one stroke to those that are there, without drawing them all again. */
  function clippedOnto(stroke) {
    const context = base.getContext("2d");
    context.save();
    context.beginPath();
    context.rect(0, 0, width, height);
    context.clip();
    paint(context, stroke);
    context.restore();
  }

  const fingers = new Map();
  let moving = false; // Fingers move the sheet until all of them are up.
  let drag = null; // A mouse with another button does too.
  stage.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    document.activeElement?.blur?.();
    try { stage.setPointerCapture(e.pointerId); } catch { /* Already up again. */ }
    if (e.pointerType === "touch") {
      // A hand that rests on the screen while the pen writes.
      if ((live && !live.touch) || (rubber && !fingers.has(rubber.id))) return;
      fingers.set(e.pointerId, at(e));
      if (fingers.size > 1) {
        // The first finger didn't mean to draw.
        if (live && live.raw.length < 12) { live = null; soon(false); } else finish();
        rubber = null;
        moving = true;
      } else if (finger) start(e);
      else moving = true;
      return;
    }
    if (e.pointerType === "pen") {
      fingers.clear();
      moving = false;
      if (live?.touch) { live = null; soon(false); }
      // With a pen in the hand, fingers move the sheet, unless the user wants it otherwise.
      if (localStorage.getItem("finger") == null && finger) { finger = false; drawTools(); }
    }
    if (live || rubber) return;
    if (e.pointerType === "mouse" && e.button !== 0) drag = at(e);
    else start(e);
  });
  stage.addEventListener("pointermove", (e) => {
    if (fingers.has(e.pointerId) && moving) {
      const before = [...fingers.values()].slice(0, 2);
      fingers.set(e.pointerId, at(e));
      const now = [...fingers.values()].slice(0, 2);
      const middle = (list) => [0, 1].map((k) => list.reduce((sum, p) => sum + p[k], 0) / list.length);
      const [from, to] = [middle(before), middle(now)];
      const apart = (list) => (list.length > 1 ? Math.max(20, Math.hypot(list[0][0] - list[1][0], list[0][1] - list[1][1])) : 1);
      place(x + to[0] - from[0], y + to[1] - from[1]);
      if (now.length > 1) zoom(apart(now) / apart(before), ...to);
    } else if (drag && e.pointerType === "mouse") {
      const now = at(e);
      place(x + now[0] - drag[0], y + now[1] - drag[1]);
      drag = now;
    } else if (live?.id === e.pointerId) {
      const list = e.getCoalescedEvents?.() ?? [];
      for (const one of list.length ? list : [e]) extend(one);
      soon(false);
    } else if (rubber?.id === e.pointerId) erase(e);
  });
  for (const name of ["pointerup", "pointercancel"]) stage.addEventListener(name, (e) => {
    fingers.delete(e.pointerId);
    if (!fingers.size) moving = false;
    if (e.pointerType === "mouse") drag = null;
    if (live?.id === e.pointerId || rubber?.id === e.pointerId) finish();
  });
  stage.addEventListener("contextmenu", (e) => e.preventDefault());
  stage.addEventListener("wheel", (e) => {
    e.preventDefault();
    if (e.ctrlKey) zoom(Math.exp(-e.deltaY * (Math.abs(e.deltaY) < 40 ? 0.01 : 0.002)), ...at(e));
    else place(x - (e.shiftKey ? e.deltaY : e.deltaX), y - (e.shiftKey ? 0 : e.deltaY));
  }, { passive: false });

  // ---- buttons ----
  const changed = () => strokes !== first || paper !== firstPaper;
  const close = () => { if (!changed() || confirm(t("leave_unsaved"))) { ended.abort(); onClose(); } };
  const small = (name, words, work, props = {}) => h("button", { type: "button", class: "round", "aria-label": words, title: words, onclick: work, ...props }, icon(name));
  const [undoing, redoing] = [small("undo", t("pad_undo"), undo), small("redo", t("pad_redo"), redo)];
  const tools = h("div", { class: "pad-tools" });
  function drawTools() {
    undoing.disabled = !past.length;
    redoing.disabled = !future.length;
    const mine = chosen[tool];
    const pick = (what) => { what(); drawTools(); };
    const kinds = ["pen", "marker", "eraser"].map((name) => small(name, t(`pad_${name}`), () => pick(() => { tool = name; }), { "aria-pressed": String(tool === name) }));
    const focused = tools.contains(document.activeElement) && [...tools.querySelectorAll("button")].indexOf(document.activeElement);
    const colors = mine && COLORS[tool].map((color, i) => {
      const dot = h("i", {});
      dot.style.background = color;
      return h("button", { type: "button", class: "round swatch", "aria-label": t("pad_color", { n: i + 1 }), "aria-pressed": String(mine.color === i), onclick: () => pick(() => { mine.color = i; }) }, dot);
    });
    const sizes = mine && SIZES[tool].map((_, i) => {
      const dot = h("i", {});
      dot.style.width = dot.style.height = `${[5, 10, 17][i]}px`;
      return h("button", { type: "button", class: "round swatch size", "aria-label": t(`pad_size_${i}`), title: t(`pad_size_${i}`), "aria-pressed": String(mine.size === i), onclick: () => pick(() => { mine.size = i; }) }, dot);
    });
    tools.replaceChildren(...[
      h("div", { role: "group" }, kinds, small("finger", t("pad_finger"), () => pick(() => { finger = !finger; localStorage.setItem("finger", finger ? "1" : "0"); }), { "aria-pressed": String(finger), class: "round touch-only" })),
      colors && h("div", { role: "group" }, colors), sizes && h("div", { role: "group" }, sizes),
      choosePaper && h("select", { "aria-label": t("pad_paper"), onchange: (e) => { paper = e.target.value; localStorage.setItem("paper", paper); soon(true); onDraw?.(); } },
        PAPERS.map((name) => h("option", { value: name, selected: name === paper }, t(`paper_${name}`)))),
    ].filter(Boolean));
    if (typeof focused === "number") tools.querySelectorAll("button")[focused]?.focus();
  }
  drawTools();

  const el = h("div", { class: "pad", role: "dialog", "aria-label": title },
    h("header", {}, small("close", t("close"), close), h("strong", {}, title), undoing, redoing,
      h("span", { class: "pad-zoom" }, small("minus", t("smaller"), () => zoom(1 / 1.25)), small("plus", t("larger"), () => zoom(1.25))), buttons),
    stage, tools);
  const ended = new AbortController();
  document.addEventListener("keydown", (e) => {
    if (!el.isConnected || document.querySelector("dialog[open]")) return;
    const key = e.key.toLowerCase();
    if ((e.ctrlKey || e.metaKey) && (key === "z" || key === "y")) {
      e.preventDefault();
      (key === "y" || e.shiftKey ? redo : undo)();
    } else if (key === "escape") close();
  }, { signal: ended.signal });
  return { el, value: () => ({ strokes, paper }), changed, end: () => { ended.abort(); el.remove(); } };
}

// ---------- drawings on a typed note ----------

/** The parts of a note that drawings hold on to: paragraphs, pictures, items of a list, rows of a table. */
const partsOf = (paper) => [...paper.querySelectorAll(":scope > :not(ul, ol, blockquote, .wide-table), li, tr, blockquote > :not(ul, ol, blockquote)")];

/** Where everything in a note is. The server needs it to set the note in the same way. */
function measure(paper, nameOf) {
  const box = paper.getBoundingClientRect();
  const scale = box.width / NOTE_WIDTH;
  const area = (r) => [r.left - box.left, r.top - box.top, r.right - box.left, r.bottom - box.top].map((v) => near(v / scale));
  const parts = partsOf(paper);
  const places = parts.map((part) => area(part.getBoundingClientRect()));
  const items = [];
  const sizes = new Map();
  const sizeOf = (el) => sizes.get(el) ?? (sizes.set(el, parseFloat(getComputedStyle(el).fontSize)), sizes.get(el));
  const range = document.createRange();
  const walk = document.createTreeWalker(paper, NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) {
    const node = walk.currentNode;
    let line = null;
    const token = (from, to) => {
      range.setStart(node, from);
      range.setEnd(node, to);
      const rects = range.getClientRects();
      // A long word can be broken into several lines.
      if (rects.length > 1 && to - from > 1) return [...node.data.slice(from, to)].reduce((i, c) => (token(i, i + c.length), i + c.length), from);
      if (!rects.length) return;
      const place = area(rects[0]);
      if (line && Math.abs(line.item.area[1] - place[1]) < 3) {
        line.item.text = node.data.slice(line.from, to);
        line.item.area[2] = place[2];
      } else {
        line = { from, item: { text: node.data.slice(from, to), area: place, size: sizeOf(node.parentElement) } };
        items.push(line.item);
      }
    };
    for (const m of node.data.matchAll(/[\u2e80-\uffff]|[^\s\u2e80-\uffff]+/gu)) token(m.index, m.index + m[0].length);
  }
  for (const image of paper.querySelectorAll("img")) items.push({ picture: nameOf(image), area: area(image.getBoundingClientRect()) });
  for (const box of paper.querySelectorAll("input")) items.push({ text: box.checked ? "☑" : "☐", area: area(box.getBoundingClientRect()), size: 18 });
  for (const item of paper.querySelectorAll("li:not(.task)")) {
    const list = item.parentElement;
    const text = list.tagName === "OL" ? `${list.start + [...list.children].indexOf(item)}.` : "•";
    const [left, upper] = area(item.getBoundingClientRect());
    items.push({ text, area: [left - 5 - text.length * 8, upper, left - 5, upper + 27], size: 17 });
  }
  return {
    height: near(box.height / scale), tops: places.map((p) => p[1]), ends: places.map((p) => p[3]), items,
    keys: parts.map((part) => `${part.tagName} ${part.textContent} ${[...part.querySelectorAll("img")].map(nameOf)}`),
    pictures: parts.map((part) => [...part.querySelectorAll("img")].map(nameOf)),
  };
}

const lifted = (stroke, by, at) => {
  const { at: _, ...rest } = stroke;
  return { ...rest, ...(at == null ? {} : { at }), points: stroke.points.map(([px, py, w]) => [px, near(py + by), w]) };
};
/** Strokes with heights from the top of the sheet. */
const onSheet = (strokes, tops) => strokes.map((s) => lifted(s, tops[s.at] ?? 0));
/** The other way round: every stroke belongs to the part it is on. */
function onParts(strokes, { tops, ends }) {
  return strokes.map((s) => {
    const { box } = shape(s);
    const middle = (box[1] + box[3]) / 2;
    let at = null, least = Infinity;
    tops.forEach((upper, i) => {
      const off = Math.max(upper - middle, middle - ends[i], 0);
      // The last of several is the innermost.
      if (off < least || off === 0) [least, at] = [off, i];
    });
    return lifted(s, -(tops[at] ?? 0), at);
  });
}

/** After the text has changed, every stroke goes to where its part is now. */
export function follow(strokes, old, now) {
  if (old.keys.length === now.keys.length && old.keys.every((k, i) => k === now.keys[i])) return strokes;
  const [a, b] = [old.keys, now.keys];
  let head = 0, tail = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head++;
  while (tail < a.length - head && tail < b.length - head && a.at(-1 - tail) === b.at(-1 - tail)) tail++;
  const to = a.map((_, i) => (i < head ? i : i >= a.length - tail ? i - a.length + b.length : null));
  const [m, n] = [a.length - head - tail, b.length - head - tail];
  if (m && n && m * n < 4e6) {
    // The longest list of parts that both have in the same order.
    const best = Array.from({ length: m + 1 }, () => new Uint16Array(n + 1));
    for (let i = m - 1; i >= 0; i--) for (let j = n - 1; j >= 0; j--) best[i][j] = a[head + i] === b[head + j] ? best[i + 1][j + 1] + 1 : Math.max(best[i + 1][j], best[i][j + 1]);
    for (let i = 0, j = 0; i < m && j < n; ) {
      if (a[head + i] === b[head + j]) to[head + i++] = head + j++;
      else if (best[i + 1][j] >= best[i][j + 1]) i++;
      else j++;
    }
  }
  // Parts that were moved elsewhere.
  const free = new Set(b.keys());
  to.forEach((j) => free.delete(j));
  a.forEach((key, i) => {
    const j = to[i] == null && [...free].find((o) => b[o] === key);
    if (typeof j === "number") { to[i] = j; free.delete(j); }
  });
  // Parts that were changed: the one in the same place between the others.
  a.forEach((_, i) => {
    if (to[i] != null) return;
    const j = i ? (to[i - 1] ?? -1) + 1 : 0;
    if (free.has(j)) { to[i] = j; free.delete(j); }
  });
  const there = new Set(now.pictures.flat());
  return strokes.flatMap((s) => {
    if (s.at == null || to[s.at] != null) return [s.at == null ? s : { ...s, at: to[s.at] }];
    // What was drawn on a picture goes with it.
    if (old.pictures[s.at]?.length && !old.pictures[s.at].some((name) => there.has(name))) return [];
    let i = s.at;
    while (i >= 0 && to[i] == null) i--;
    if (i < 0) return [lifted(s, old.tops[s.at] ?? 0)];
    return [lifted(s, old.tops[s.at] - old.tops[i], to[i])];
  });
}

function overlay(strokes, height) {
  const make = (name, props) => {
    const el = document.createElementNS(SVG, name);
    for (const [key, value] of Object.entries(props)) el.setAttribute(key, value);
    return el;
  };
  const svg = make("svg", { viewBox: `0 0 ${NOTE_WIDTH} ${height}`, width: NOTE_WIDTH, height, fill: "none", "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" });
  for (const s of strokes) for (const [width, points] of runs(s.points)) {
    svg.append(make("path", { d: `M${points.map((p) => `${p[0]} ${p[1]}`).join("L")}`, stroke: s.color, "stroke-width": width, ...(s.tool === "marker" ? { "stroke-opacity": SEE_THROUGH } : {}) }));
  }
  return svg;
}

/** A note on paper that has the same width everywhere, so that drawings stay on their words. It is shown larger or
 * smaller to fit the screen. */
export function notePaper(h, content, nameOf) {
  const paper = h("article", { class: "paper fixed" }, content);
  const sheet = h("div", { class: "inked-sheet" }, paper);
  const el = h("div", { class: "inked" }, sheet);
  let strokes = [], svg = null;
  const fit = () => {
    if (!el.clientWidth) return;
    const scale = el.clientWidth / NOTE_WIDTH;
    sheet.style.transform = `scale(${scale})`;
    const upper = paper.getBoundingClientRect().top, now = paper.getBoundingClientRect().width / NOTE_WIDTH;
    const placed = onSheet(strokes, strokes.length ? partsOf(paper).map((p) => (p.getBoundingClientRect().top - upper) / now) : []);
    const height = Math.max(paper.offsetHeight, ...placed.map((s) => shape(s).box[3] + 10));
    el.style.height = `${height * scale}px`;
    svg?.remove();
    svg = placed.length ? overlay(placed, height) : null;
    if (svg) sheet.append(svg);
  };
  const watch = new ResizeObserver(fit);
  watch.observe(el);
  watch.observe(paper);
  return {
    el,
    set: (next) => { strokes = next; fit(); },
    /** Once all pictures have their size. */
    measure: async () => {
      await Promise.all([...paper.querySelectorAll("img")].map((image) => { image.loading = "eager"; return image.decode().catch(() => {}); }));
      return measure(paper, nameOf);
    },
    copy: () => paper.cloneNode(true),
  };
}

/** The drawing on a note as it is stored. */
export function inkOf(strokes, { height, tops, items }) {
  const lowest = Math.max(0, ...onSheet(strokes, tops).map((s) => shape(s).box[3] + 10));
  return { width: NOTE_WIDTH, height: near(Math.max(height, lowest)), paper: "plain", strokes, tops, items };
}

/** Draw on a note. `done` gets the strokes, each with the part it is on. */
export function drawOn(tools, place, layout, strokes, done, cancelled, title) {
  const { h, t } = tools;
  const placed = onSheet(strokes, layout.tops);
  const height = Math.max(NOTE_HEIGHT, layout.height, ...placed.map((s) => shape(s).box[3])) + 160;
  const board = pad({
    ...tools, title, width: NOTE_WIDTH, height, ground: place.copy(), strokes: placed,
    onClose: () => { board.end(); cancelled(); },
    buttons: h("button", { type: "button", class: "primary", onclick: () => {
      const now = board.value().strokes;
      const same = !board.changed();
      board.end();
      done(same ? strokes : onParts(now, layout), !same);
    } }, t("pad_done")),
  });
  return board.el;
}
