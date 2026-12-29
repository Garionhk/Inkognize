import * as camera from "/camera.js";
import { fromIso, iso, plusDays, readDates, wholeMonth, wholeWeek } from "/dates.js";
import { markdown } from "/markdown.js";
import { drawOn, follow as moveInk, inkOf, notePaper, pad, PAPERS } from "/pad.js";
import { language, setLanguage, t } from "/text.js";
import { swipes, zoomable } from "/viewer.js";

// ---------- small helpers ----------

/** Build an element. Text is always inserted as text, never as HTML. */
function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props ?? {})) {
    if (value == null || value === false) continue;
    if (key.startsWith("on")) el.addEventListener(key.slice(2), value);
    else if (key in el && typeof value !== "string") el[key] = value;
    else el.setAttribute(key, value === true ? "" : value);
  }
  add(el, ...children);
  return el;
}

/** Append, skipping what isn't there. The browser's own `append` writes "null". */
function add(el, ...children) {
  el.append(...children.flat(3).filter((c) => c != null && c !== false));
}

const $ = (selector) => document.querySelector(selector);
const main = $("#main");

let toastTimer;
function toast(text) {
  $("#toast").textContent = text;
  $("#toast").className = "on";
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => ($("#toast").className = ""), 4500);
}

class ApiError extends Error {
  constructor(key) {
    super(t(`e_${key}`));
    this.key = key;
  }
}

async function api(method, path, body, { refresh = false } = {}) {
  const headers = { "x-inkognize": "1" };
  if (refresh) headers["x-refresh"] = "1";
  const raw = body instanceof Blob;
  if (body && !raw) headers["content-type"] = "application/json";
  let answer;
  try {
    answer = await fetch(`/api/${path}`, { method, headers, body: raw ? body : body && JSON.stringify(body), signal: refresh ? AbortSignal.timeout(10000) : null });
  } catch {
    throw new ApiError("offline");
  }
  const data = await answer.json().catch(() => ({}));
  if (!answer.ok) {
    const key = data.error ?? (answer.status === 413 ? "too_big" : "internal");
    if (key === "locked" && state.open) {
      state.open = false;
      show();
    }
    throw new ApiError(key);
  }
  return data;
}

/** Run an action from a button: no double taps, and errors are shown. */
function act(work) {
  return async (event) => {
    event?.preventDefault?.();
    const button = event?.submitter ?? event?.currentTarget;
    if (button?.disabled) return;
    if (button) button.disabled = true;
    try {
      await work(event);
    } catch (e) {
      if (!(e instanceof ApiError)) console.error(e);
      toast(e instanceof ApiError ? e.message : t("e_internal"));
    } finally {
      if (button) button.disabled = false;
    }
  };
}

const imageUrl = (id, kind) => `/api/versions/${id}/image/${kind}`;
const numberOf = (p) => (p.number ? `${p.number}${p.suffix ?? ""}` : "");
/** A01-12, or A01-12a for a second page with the same number. */
const pageLabel = (p) => (p.number ? `${p.code}-${numberOf(p)}` : p.code);
/** Set CSS variables. A `style` attribute would be refused by the content policy. */
function look(el, values) {
  for (const [key, value] of Object.entries(values)) el.style.setProperty(`--${key}`, value);
  return el;
}

const ICONS = {
  text: ["M5 5.500h14M12 5.500V19M9 19h6"],
  pen: ["M4 20l1.2-4.6L16.4 4.2a2 2 0 0 1 2.8 0l.6.6a2 2 0 0 1 0 2.8L8.6 18.8z", "m14.5 6.2 3.4 3.4"], marker: ["M8.5 14.5 16 4.5l4 3-7.500 10z", "M8.500 14.5 7 18.500l4 .5 1.500-1.500", "M4 21h8"],
  eraser: ["m4 14.500 9-9a1.800 1.800 0 0 1 2.500 0l4 4a1.800 1.800 0 0 1 0 2.500L13 18.500H8z", "m8.500 10 6.500 6.500", "M8 21h12"], undo: ["M8.500 5 4 9.500 8.500 14", "M4 9.500h10a5 5 0 0 1 0 10h-4"], redo: ["m15.500 5 4.500 4.500-4.500 4.500", "M20 9.500H10a5 5 0 0 0 0 10h4"],
  finger: ["M9 11.500V5a1.700 1.700 0 0 1 3.400 0v6l5 1.200a2 2 0 0 1 1.500 2.300l-.9 5.500h-7.500l-4.700-5.500a1.500 1.500 0 0 1 2.200-2z"], picture: ["M3.500 5h17v14h-17z", "m4 16.500 5-5 4 4 2.500-2.500 4.500 4.500", "M15 9.200h.01"],
  search: ["M4.5 11a6.5 6.5 0 1 0 13 0a6.5 6.5 0 1 0-13 0", "m16 16 4.5 4.5"],
  camera: ["M3.5 7.5h4l1.6-2.5h5.8l1.6 2.5h4v11.5h-17z", "M8.4 13a3.6 3.6 0 1 0 7.2 0a3.6 3.6 0 1 0-7.2 0"],
  settings: ["M4 7h9M18 7h2M4 17h2M11 17h9", "M13.1 7a2.4 2.4 0 1 0 4.8 0a2.4 2.4 0 1 0-4.8 0", "M6.1 17a2.4 2.4 0 1 0 4.8 0a2.4 2.4 0 1 0-4.8 0"],
  close: ["M6 6l12 12M18 6L6 18"], more: ["M6 12h.01M12 12h.01M18 12h.01"],
  back: ["m15 5-7 7 7 7"], next: ["m9 5 7 7-7 7"], plus: ["M12 5v14M5 12h14"], minus: ["M5 12h14"],
  list: ["M9 6h11M9 12h11M9 18h11", "M4 6h.01M4 12h.01M4 18h.01"], thumbs: ["M4 4h6.5v7H4zM13.5 4H20v7h-6.5zM4 14h6.5v6H4zM13.5 14H20v6h-6.5z"],
  book: ["M6 3.5h11a2 2 0 0 1 2 2v13a2 2 0 0 1-2 2H6z", "M9.5 3.5v17"], tray: ["M4 13.5 6.5 5h11l2.5 8.5V19H4z", "M4 13.5h4.5a3.5 3.5 0 0 0 7 0H20"], tune: ["M4 8h9M19 8h1M4 16h1M11 16h9", "M13.4 8a2.6 2.6 0 1 0 5.2 0a2.6 2.6 0 1 0-5.2 0", "M5.4 16a2.6 2.6 0 1 0 5.2 0a2.6 2.6 0 1 0-5.2 0"],
  calendar: ["M4 6h16v14H4zM4 10.5h16M8.5 3.5v4M15.5 3.5v4"], up: ["M12 19V5M6 11l6-6 6 6"], down: ["M12 5v14M6 13l6 6 6-6"],
};
const SVG = "http://www.w3.org/2000/svg";
function icon(name) {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("class", "icon");
  svg.setAttribute("aria-hidden", "true");
  for (const d of ICONS[name]) {
    const path = document.createElementNS(SVG, "path");
    path.setAttribute("d", d);
    svg.append(path);
  }
  return svg;
}

/** The boxed code, as it is written on the page. */
const tag = (text, extra = "") => h("span", { class: `tag ${extra}` }, text);

function field(label, input, help) {
  return h("label", { class: "field" }, h("span", {}, label), input, help && h("small", {}, help));
}

function dialog(title, ...body) {
  const box = h("dialog", { onclose: () => box.remove() }, h("header", {}, h("h2", {}, title),
    h("button", { class: "quiet", type: "button", onclick: () => box.close() }, t("close"))), ...body);
  document.body.append(box);
  box.showModal();
  return box;
}

/** On a phone, what a page or notebook can do is behind one button. Its real buttons move into the panel and back. */
function moreButton() {
  return h("button", { type: "button", class: "round phone", "aria-label": t("menu"), title: t("menu"), onclick: (e) => {
    const lists = [...e.currentTarget.closest(".book").querySelectorAll(".for-menu")];
    borrow(t("menu"), lists).addEventListener("click", (e) => { if (e.target.closest(".for-menu button")) e.currentTarget.close(); });
  } }, icon("more"));
}

/** A panel that borrows elements of the page while it is open. */
function borrow(title, elements, wrap = (el) => el) {
  const places = elements.map((el) => {
    const place = document.createComment("");
    el.replaceWith(place);
    return place;
  });
  const box = dialog(title, ...elements.map(wrap));
  box.classList.add("menu");
  box.addEventListener("close", () => places.forEach((place, i) => place.replaceWith(elements[i])));
  box.addEventListener("click", (e) => {
    const { top } = box.getBoundingClientRect();
    if (e.target === box && e.clientY < top) box.close();
  });
  return box;
}

// ---------- lists of pages ----------

/** How the user likes a list, kept on this device. */
const liked = (name, otherwise) => localStorage.getItem(name) ?? otherwise;
const like = (name, value) => localStorage.setItem(name, value);

/** Light or dark, or as the device is set. */
function theme() {
  const chosen = liked("theme", "auto");
  document.documentElement.style.colorScheme = chosen === "auto" ? "" : chosen;
}

/** One of a few choices, side by side. Those with an icon keep their words for screen readers and as a tip. */
function segments(label, choices, now, choose) {
  const box = h("div", { class: "segments", role: "group", "aria-label": label }, choices.map(([value, words, image]) =>
    h("button", { type: "button", "aria-pressed": String(value === now), "aria-label": image && words, title: image && words, onclick: (e) => {
      for (const b of box.children) b.setAttribute("aria-pressed", String(b === e.currentTarget));
      choose(value);
    } }, image ? icon(image) : words)));
  return box;
}
/** Thumbnails or a list. `place` has its own choice. */
const layoutChoice = (place, redraw) => segments(t("layout"), [["list", t("as_list"), "list"], ["thumbs", t("as_thumbs"), "thumbs"]], liked(`layout-${place}`, "list"),
  (value) => { like(`layout-${place}`, value); redraw(); });

/** Opening a page from this list lets the user go on to the next one in it. */
function follow(box, ids, search = () => null) {
  box.addEventListener("click", (e) => {
    if (!e.defaultPrevented && e.target.closest('a[href^="#/page/"]')) trail = { ids: ids(), from: location.hash || "#/notebooks", search: search() };
  });
  return box;
}

/** More about a page, while the mouse is over it or after a long press. */
const peek = {
  box: null,
  hide() {
    this.box?.remove();
    this.box = null;
  },
  show(at, p) {
    this.hide();
    const opening = openingOf(p);
    const title = p.about || opening.split("\n")[0].slice(0, 70);
    this.box = h("div", { class: "peek", role: "tooltip" },
      h("div", { class: "head" }, p.code ? tag(pageLabel(p), p.check ? "unsure" : "") : h("span", { class: "muted" }, t("not_filed")),
        h("span", { class: "muted" }, new Date(p.created * 1000).toLocaleString(language(), { weekday: "short", day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" }))),
      p.code && p.title && h("small", {}, p.title),
      title && h("strong", {}, title),
      (p.summary || opening) && h("p", {}, p.summary || opening.slice(0, 220)),
      p.todos?.length > 0 && h("ul", { class: "todos" }, p.todos.slice(0, 5).map((x) => h("li", {}, x))),
      p.versions > 1 && h("small", {}, t("photos_n", { n: p.versions })),
      p.reasons?.length > 0 && reasons(p),
      !title && !p.reasons?.length && h("p", { class: "muted" }, t("nothing_read")));
    document.body.append(this.box);
    // Beside the page if there is room, otherwise below or above it.
    const r = at.getBoundingClientRect(), w = this.box.offsetWidth, tall = this.box.offsetHeight, gap = 10;
    const beside = r.right + gap + w < innerWidth ? r.right + gap : r.left - gap - w > 0 ? r.left - gap - w : null;
    const left = beside ?? r.left + r.width / 2 - w / 2;
    const top = beside != null ? r.top : r.bottom + gap + tall < innerHeight ? r.bottom + gap : r.top - gap - tall;
    this.box.style.left = `${Math.max(gap, Math.min(innerWidth - w - gap, left))}px`;
    this.box.style.top = `${Math.max(gap, Math.min(innerHeight - tall - gap, top))}px`;
  },
  on(el, p) {
    let timer, long = false;
    const soon = (wait) => { clearTimeout(timer); timer = setTimeout(() => { if (el.isConnected) { long = wait > 400; this.show(el, p); } }, wait); };
    el.addEventListener("pointerenter", (e) => { if (e.pointerType === "mouse") soon(300); });
    el.addEventListener("pointerleave", (e) => { clearTimeout(timer); if (e.pointerType === "mouse") this.hide(); });
    el.addEventListener("pointerdown", (e) => { long = false; clearTimeout(timer); if (e.pointerType !== "mouse") soon(450); });
    for (const event of ["pointerup", "pointercancel", "pointermove"]) el.addEventListener(event, (e) => {
      if (e.pointerType !== "mouse" && (event !== "pointermove" || Math.hypot(e.movementX, e.movementY) > 4)) clearTimeout(timer);
    });
    // The finger that asked for more doesn't also open the page.
    el.addEventListener("contextmenu", (e) => { if (e.pointerType !== "mouse") e.preventDefault(); });
    el.addEventListener("click", (e) => { if (long) { long = false; e.preventDefault(); e.stopImmediatePropagation(); } });
    return el;
  },
};
document.addEventListener("pointerdown", () => peek.hide(), true);
document.addEventListener("scroll", () => peek.hide(), { capture: true, passive: true });

/** The first words of a page, without the signs that Markdown has. */
function openingOf(p) {
  const words = (p.parts ?? []).map(([text]) => text).join("").trim();
  return p.typed ? words.replace(/(?<!!)\[([^\]]+)\]\((?:<[^>]*>|[^)]*)\)/g, "$1").replace(/!\[[^\]]*\]\([^)]*\)|\[\[|\]\]|\*\*|==|`|^\s*(#+|>)\s/gm, "").trim() : words;
}

/** The small picture of a page. A typed note shows its first words instead. */
function thumb(p) {
  if (p.ready) return h("img", { src: imageUrl(p.id, "thumb"), alt: "", loading: "lazy", draggable: "false" });
  if (!p.typed) return h("i", { class: "blank" });
  return h("i", { class: "blank typed", "aria-hidden": "true" }, h("b", {}, p.about || ""), openingOf(p).slice(0, 160));
}

/** A page as a small picture. */
const tile = (p, words, day) => peek.on(h("a", { class: "tile", href: `#/page/${p.id}`, "data-id": String(p.id), draggable: "false" },
  thumb(p),
  h("span", { class: p.check ? "bad" : "" }, words, p.versions > 1 && ` ×${p.versions}`, day && h("small", {}, day))), p);

// ---------- state and navigation ----------

const state = { reading: 0, reading_seconds: 0, again: 0, ready: true, normal: true, recovery: "none", open: false, online: true, misses: 0, lost: 0, review: 0, notebooks: [], next: null };
let batch = null; // Notebook being captured, or null.
let spread = localStorage.getItem("spread") === "1";
let refresh = null; // Updates the current screen, if it can.
let turnPages = null; // Goes to the next page (1) or the one before (-1), on the screen with one page.
let trail = null; // The list a page was opened from: its pages in order, its address, and what was searched for.
let unsaved = null; // The address of a screen with words that are not saved yet.
let held = null; // A screen with such words, while the app is locked.
let screenWords = null; // Takes the words from the search box at the top, on the screen with the days.

async function loadState(options) {
  try {
    const fresh = await api("GET", "state", null, options);
    Object.assign(state, { problem: null, next_try: null, waiting: 0, failed: 0, reading: 0, reading_seconds: 0, again: 0 }, fresh, { online: true, misses: 0, quit: state.quit === fresh.run && state.quit });
  } catch {
    // One lost answer is no reason to take the user away from a page.
    state.misses++;
    if (!options?.refresh || state.misses > 1) state.online = false;
  }
}

async function loadNotebooks(options) {
  const { notebooks, next } = await api("GET", "notebooks", null, options);
  state.notebooks = notebooks;
  state.next = next;
  batch = notebooks.find((n) => n.id === batch?.id && !n.archived) ?? null;
}

const active = () => state.notebooks.filter((n) => !n.archived);
const notebook = (id) => state.notebooks.find((n) => n.id === id);

const screens = { notebooks: shelf, days, review, settings, capture, trash, import: importNotes, search: days };
/** Where a screen without its own place in the navigation belongs. */
const PLACE = { "": "notebooks", notebook: "notebooks", page: "notebooks", write: "notebooks", draw: "notebooks", redraw: "notebooks", search: "days", trash: "settings", import: "settings" };
const address = () => location.hash.slice(2).split("/");

/** Built once, then only updated: the search box must keep its focus and its words. */
function drawNav() {
  const nav = $("#nav");
  const [name, id] = address();
  // A page belongs to the list it was opened from.
  const list = name === "page" && trail?.ids.includes(Number(id)) ? trail.from.split("/")[1] : name;
  const here = PLACE[list] ?? list;
  nav.hidden = !state.open || !state.online;
  if (nav.dataset.language !== language()) {
    nav.dataset.language = language();
    const words = h("input", { type: "search", placeholder: t("search_box"), "aria-label": t("search_box"), autocomplete: "off", spellcheck: "false", enterkeyhint: "search",
      oninput: () => screenWords?.(words.value) });
    nav.replaceChildren(
      h("a", { class: "brand", href: "#/notebooks" }, "墨識 Inkognize"),
      ...["notebooks", "days", "review"].map((place) => h("a", { href: `#/${place}`, "data-place": place }, icon({ notebooks: "book", days: "calendar", review: "tray" }[place]), h("span", {}, t(place === "review" ? "sort" : place)), place === "review" && h("b", { hidden: true }))),
      h("form", { class: "find", role: "search", onsubmit: (e) => {
        e.preventDefault();
        if (screenWords) return;
        seekIn(0).words = words.value;
        location.hash = "#/days";
      } }, icon("search"), words),
      h("a", { class: "round", href: "#/settings", "data-place": "settings", "aria-label": t("settings") }, icon("settings")),
      h("a", { class: "copy", href: "#/capture", "data-place": "capture", "aria-label": t("copy_page"), onclick: () => {
        // From an open notebook, the photos go into it.
        const [from, which] = address();
        const n = from === "notebook" && notebook(Number(which));
        if (n && !n.archived) batch = n;
      } }, icon("camera"), h("span", {}, t("copy_page"))));
  }
  for (const a of nav.querySelectorAll("[data-place]")) {
    if (a.dataset.place === here) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  }
  const count = nav.querySelector("b");
  count.hidden = !state.review;
  count.textContent = String(state.review);
}

let turn = 0;
async function show() {
  if (state.online && state.open) state.lost = 0;
  const mine = ++turn;
  const closed = !state.online || !state.ready || !state.open;
  // What isn't saved yet waits in memory while the app is locked or the server is away.
  if (closed && unsaved) held = { address: unsaved, nodes: [...main.childNodes], style: main.className };
  unsaved = null;
  camera.stop();
  refresh = null;
  screenWords = null;
  turnPages = null;
  peek.hide();
  const words = $("#nav input");
  if (words && document.activeElement !== words) words.value = "";
  document.querySelectorAll("dialog").forEach((d) => d.close());
  drawNav();
  document.body.classList.toggle("closed", !state.open || !state.online);
  document.body.classList.toggle("camera", state.online && state.open && address()[0] === "capture");
  const [name, id] = address();
  if (held && !closed) {
    const { address: there, nodes, style } = held;
    held = null;
    if (there === location.hash) {
      main.replaceChildren(...nodes);
      main.className = style;
      unsaved = there;
      return;
    }
  }
  let view;
  try {
    if (!state.online) view = serverOff();
    else if (!state.ready) view = setup();
    else if (!state.open) view = unlock();
    else if (name === "notebook") view = await notebookPages(Number(id));
    else if (name === "page") view = await pageView(Number(id));
    else if (name === "write") view = await writeNote(Number(id));
    else if (name === "draw") view = await drawSheet(Number(id));
    else if (name === "redraw") view = await drawSheet(null, Number(id));
    else view = await (screens[name] ?? shelf)();
  } catch (e) {
    if (!(e instanceof ApiError)) console.error(e);
    view = h("p", { class: "empty" }, e.message);
  }
  // A newer screen was asked for while this one loaded.
  if (mine !== turn) return;
  main.replaceChildren(view);
  drawReading();
  main.className = view.dataset?.wide ? "wide" : "";
  view.dispatchEvent(new CustomEvent("shown"));
  window.scrollTo(0, 0);
}

// ---------- password ----------

const secret = (name, autocomplete, minlength = autocomplete === "new-password" ? "10" : null) =>
  h("input", { type: "password", name, required: true, autocomplete, minlength: state.normal ? minlength : null });
const lengthHelp = () => (state.normal ? t("e_password_short") : null);

/** The second password, typed twice. "off": a password manager must not save it as the first. */
const newSecond = () => [
  field(t("second"), secret("second", "off", "16"), state.normal ? t("second_help") : null),
  field(t("second_again"), secret("second_again", "off", "16")),
];

/** The picture of the login page, kept in memory for when the server is off. */
let garden = "/art/garden-wide.webp";
fetch(garden).then((r) => (r.ok ? r.blob() : null)).then((b) => { if (b) garden = URL.createObjectURL(b); }).catch(() => {});

function gate(title, intro, ...rest) {
  const strip = () => h("img", { class: "strip-art", src: garden, alt: "" });
  return h("section", { class: "gate" }, strip(), h("div", { class: "label" }, h("p", { class: "brand" }, "墨識 Inkognize"), h("h1", {}, title), intro && h("p", {}, intro),
    !state.normal && h("p", { class: "notice" }, t("testing")), ...rest), strip());
}

function setup() {
  const submit = act(async (event) => {
    const form = new FormData(event.target);
    if (state.normal) {
      if (form.get("password") !== form.get("again")) return toast(t("passwords_differ"));
      if (form.get("second") !== form.get("second_again")) return toast(t("seconds_differ"));
    }
    await api("POST", "setup", { password: form.get("password"), second: form.get("second") ?? "" });
    await enter();
  });
  return gate(t("setup_title"), t("setup_intro"), h("form", { onsubmit: submit },
    field(t("password"), secret("password", "new-password"), lengthHelp()),
    ...(state.normal ? [field(t("password_again"), secret("again", "new-password")), ...newSecond()] : []),
    h("button", { class: "primary" }, t("create"))), restoreBackup());
}

function unlock() {
  const submit = act(async (event) => {
    await api("POST", "unlock", { password: new FormData(event.target).get("password") });
    await enter();
  });
  const view = gate(t("unlock_title"), null, h("form", { onsubmit: submit },
    field(t("password"), secret("password", "current-password")),
    h("button", { class: "primary" }, t("unlock"))),
    state.recovery !== "none" && h("button", { class: "quiet", onclick: () => main.replaceChildren(recover()) }, t(state.recovery === "key" ? "forgot_key" : "forgot")));
  view.addEventListener("shown", () => view.querySelector("input").focus());
  return view;
}

/** The login page when Inkognize is not running on the PC, or can't be reached. */
function serverOff() {
  // These can't be sent any more, and nothing is kept.
  state.lost += outgoing.filter((p) => !p.stored).length;
  outgoing = [];
  const again = act(async () => {
    state.misses = 2;
    await tick();
    if (!state.online) toast(t("server_still_off"));
  });
  if (state.quit) return gate(t("quit_done"), null, h("p", { role: "status" }, t("quit_done_sub")),
    h("form", { onsubmit: again }, h("button", {}, t("try_again"))));
  return gate(t("unlock_title"), null, h("div", { class: "notice", role: "alert" }, h("p", { class: "bad" }, t("server_off")), h("p", {}, t("server_off_sub"))),
    h("form", { onsubmit: again }, field(t("password"), h("input", { type: "password", disabled: true })), h("button", { class: "primary" }, t("try_again"))),
    state.lost > 0 && h("p", { class: "bad" }, t(state.lost === 1 ? "lost_1" : "lost_n", { n: state.lost })));
}

function recover() {
  const submit = act(async (event) => {
    const form = new FormData(event.target);
    if (form.get("new") !== form.get("again")) return toast(t("passwords_differ"));
    await api("POST", "recover", { password: form.get("key"), new: form.get("new") });
    await enter();
  });
  return gate(t("recover_title"), null, h("form", { onsubmit: submit },
    state.recovery === "second"
      ? field(t("second"), secret("key", "off"))
      : field(t("recovery_key"), h("input", { name: "key", required: true, autocomplete: "off", autocapitalize: "characters", spellcheck: "false" })),
    field(t("password_new"), secret("new", "new-password"), lengthHelp()),
    field(t("password_again"), secret("again", "new-password")),
    h("button", { class: "primary" }, t("recover"))),
    h("button", { class: "quiet", onclick: show }, t("back")));
}

async function enter() {
  state.lost = 0;
  await loadState();
  await loadNotebooks();
  await show();
  sendStored().catch(console.error);
}

// ---------- sending photos ----------

const PHOTOS = "image/jpeg,image/png,image/webp,image/heic,image/heif,.heic,.heif";
/** Trying again would not help with these. */
const REFUSED = ["unsupported_photo", "bad_request", "pdf_locked", "pdf_long", "too_big"];

/** Photos on their way to the server. Only in memory: nothing is stored on this device. */
let outgoing = [];

function randomId() {
  return [...crypto.getRandomValues(new Uint8Array(16))].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** Send a photo. The next one can be taken meanwhile. */
function send(blob) {
  const id = randomId();
  outgoing.push({ id, time: Date.now(), blob, spread, batch: batch?.id ?? null });
  refresh?.();
  sendWaiting();
  return id;
}

let sending = false;
async function sendWaiting() {
  if (sending || !state.open) return;
  sending = true;
  try {
    for (let photo; (photo = outgoing.find((p) => !p.error)); refresh?.()) {
      const query = new URLSearchParams({ client_id: photo.id, spread: String(photo.spread), taken: String(Math.floor(photo.time / 1000)) });
      if (photo.batch) query.set("batch", photo.batch);
      try {
        const { pages } = await api("POST", `captures?${query}`, photo.blob);
        if (pages > 1) toast(t("pdf_pages", { n: pages }));
        outgoing = outgoing.filter((p) => p !== photo);
        await photo.stored?.();
      } catch (e) {
        photo.error = REFUSED.includes(e.key) ? e.key : "not_sent";
        if (photo.error !== "not_sent") await photo.stored?.();
        toast(t(`e_${photo.error}`));
      }
    }
  } finally {
    sending = false;
  }
}

/** Earlier versions kept unsent photos on the device. Send those, then delete that storage. */
async function sendStored() {
  const db = await new Promise((done, fail) => {
    const open = indexedDB.open("inkognize", 1);
    open.onupgradeneeded = () => open.result.createObjectStore("photos", { keyPath: "id" });
    open.onsuccess = () => done(open.result);
    open.onerror = () => fail(open.error);
  });
  const run = (mode, work) => new Promise((done, fail) => {
    const request = work(db.transaction("photos", mode).objectStore("photos"));
    request.onsuccess = () => done(request.result);
    request.onerror = () => fail(request.error);
  });
  let left = await run("readonly", (s) => s.getAll());
  const finish = () => {
    if (left.length) return;
    db.close();
    indexedDB.deleteDatabase("inkognize");
  };
  for (const { error, ...photo } of left) {
    if (outgoing.some((p) => p.id === photo.id)) continue;
    outgoing.push({ ...photo, stored: async () => {
      await run("readwrite", (s) => s.delete(photo.id));
      left = left.filter((p) => p.id !== photo.id);
      finish();
    } });
  }
  finish();
  sendWaiting();
}

// ---------- capture ----------

/** The camera lies on a page of the notebook, and a photo is copied onto its ruled paper. */
async function capture() {
  await loadNotebooks({ refresh: true }).catch(() => {});
  if (batch) batch = notebook(batch.id) ?? batch;
  const video = h("video", { playsinline: "", muted: true, autoplay: true });
  const outline = h("canvas", { class: "outline", "aria-hidden": "true" });
  const hint = h("p", { class: "hint" });
  const stage = h("div", { class: "stage off" }, video, outline, hint);
  const says = h("p", { class: "says", role: "status" });
  const shutter = h("button", { class: "shutter", "aria-label": t("snap"), disabled: true });
  const files = h("input", { type: "file", accept: `${PHOTOS},application/pdf,.pdf`, multiple: true, hidden: true });
  files.addEventListener("change", act(async () => {
    for (const file of files.files) last = { id: send(file), pages: null };
    files.value = "";
    drawLast();
  }));

  const mode = segments(t("photo_of"), [[false, t("single")], [true, t("spread")]], spread, (value) => {
    spread = value;
    localStorage.setItem("spread", value ? "1" : "0");
  });

  const chooseBook = () => {
    const pick = (n) => { batch = n; drawBook(); box.close(); };
    const box = dialog(t("batch_title"), h("p", {}, t("batch_help")), h("button", { class: "row", onclick: () => pick(null) }, t("any_notebook")), covers(active(), pick));
  };
  const top = h("header", { class: "banner" });
  keepTitleFitting(top);
  const low = h("img", { class: "banner-art", alt: "" });
  const drawBook = () => {
    const art = batch ? artOf(batch) : { ...ART[0], wide: `/art/${ART[0].name}-wide.webp` };
    low.src = art.wide;
    look(finder, colors(art));
    top.replaceChildren();
    add(top,
      h("img", { class: "banner-art", src: art.wide, alt: "" }),
      h("a", { class: "round", href: batch ? `#/notebook/${batch.id}` : "#/notebooks", "aria-label": t("close_camera") }, icon("close")),
      h("h1", { class: "plate" }, batch ? batch.title || batch.code : t("any_notebook")),
      h("button", { class: "round", "aria-label": t("choose_notebook"), title: t("choose_notebook"), onclick: chooseBook }, icon("more")));
    fitTitle(top);
  };

  // The photo that was made last, and what became of it.
  let last = null;
  const drawLast = () => {
    const pages = last?.pages?.filter((p) => p.state !== "discarded") ?? [];
    const settled = pages.length && pages.every((p) => p.ready && p.state !== "pending");
    const filed = settled && pages.every((p) => p.state === "filed");
    const same = filed && new Set(pages.map((p) => p.notebook)).size === 1;
    const text = !last ? "" : last.error ? t(`e_${last.error}`) : last.failed ? t("job_failed")
      : same ? t(pages.length > 1 ? "copied_pages" : "copied_page", { book: notebook(pages[0].notebook)?.title || pages[0].code, n: pages.map(numberOf).join(", ") })
      : filed ? t("copied_to", { list: pages.map(pageLabel).join(", ") }) : settled ? t("copied_sort") : t(last.pages ? "copied_reading" : "copied_kept");
    if (says.dataset.text === text) return;
    says.dataset.text = text;
    says.replaceChildren(h("span", {}, text), ...(settled ? [
      h("button", { class: "quiet", onclick: remove }, t("delete_photo")), h("a", { href: filed ? `#/page/${pages[0].id}` : "#/review" }, t(filed ? "open_page" : "sort"))] : []));
  };
  const remove = act(async () => {
    for (const p of last.pages) await api("DELETE", `versions/${p.id}`);
    last = null;
    drawLast();
    toast(t("trashed"));
    await tick();
  });

  /** Show how the page is copied: its ink appears on ruled paper. The camera goes on behind it. */
  const copyInk = (ink) => {
    stage.querySelector(".copying")?.remove();
    const sheet = h("div", { class: "copying", "aria-hidden": "true" }, h("div", { class: "ruled" }, ink));
    look(sheet, { shape: ink.width / ink.height });
    stage.append(sheet);
    setTimeout(() => sheet.remove(), 2000);
  };

  const startCamera = async () => {
    hint.replaceChildren();
    if (!navigator.mediaDevices?.getUserMedia) {
      hint.textContent = t("camera_insecure");
      return;
    }
    try {
      if (!(await camera.start(video))) return;
      stage.classList.remove("off");
      shutter.disabled = false;
      watch();
    } catch {
      hint.replaceChildren(t("camera_denied"), h("button", { onclick: startCamera }, t("camera_retry")));
    }
  };

  let page = null; // The corners of the page in view
  /** Marks around the page, like the corners that hold a picture in an album. */
  const drawCorners = (corners, color) => {
    const sharp = Math.min(devicePixelRatio, 2);
    outline.width = video.clientWidth * sharp;
    outline.height = video.clientHeight * sharp;
    const pen = outline.getContext("2d");
    pen.lineCap = pen.lineJoin = "round";
    const at = corners.map(([x, y]) => [x * outline.width, y * outline.height]);
    const towards = (a, b) => {
      const part = Math.min(0.3, (30 * sharp) / Math.hypot(b[0] - a[0], b[1] - a[1]));
      return [a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part];
    };
    for (const [width, style] of [[6, "#14100d99"], [3, color]]) {
      pen.lineWidth = width * sharp;
      pen.strokeStyle = style;
      pen.beginPath();
      at.forEach((corner, i) => {
        pen.moveTo(...towards(corner, at[(i + 3) % 4]));
        pen.lineTo(...corner);
        pen.lineTo(...towards(corner, at[(i + 1) % 4]));
      });
      pen.stroke();
    }
  };

  const watch = () => {
    if (!video.isConnected || !video.srcObject) return;
    if (video.videoWidth && !document.hidden) {
      const seen = camera.inspect(video);
      page = seen.outline;
      const inside = page?.every(([x, y]) => x > 0.015 && y > 0.015 && x < 0.985 && y < 0.985);
      hint.textContent = t(seen.warning ?? (inside ? (spread ? "in_view_spread" : "in_view") : page ? "not_in_view" : "steady"));
      hint.classList.toggle("warn", Boolean(seen.warning));
      stage.style.setProperty("--ratio", video.videoWidth / video.videoHeight);
      drawCorners(page ?? [[0.05, 0.04], [0.95, 0.04], [0.95, 0.96], [0.05, 0.96]], seen.warning ? "#ffb454" : inside ? "#8ff0bd" : "#fffcf8");
    }
    setTimeout(watch, 220);
  };

  shutter.onclick = act(async () => {
    const written = page && camera.ink(video, page);
    const blob = await camera.take(video);
    stage.classList.remove("flash");
    void stage.offsetWidth; // Restart the animation.
    stage.classList.add("flash");
    navigator.vibrate?.(20);
    last = { id: send(blob), pages: null };
    drawLast();
    if (written) copyInk(written);
  });

  const notice = h("div");
  let sentPages = [];
  const list = follow(h("div", { class: "strip" }), () => sentPages);
  const side = h("div", { class: "side" }, notice, h("h2", {}, t("recent")), list);
  const today = h("button", { onclick: () => side.scrollIntoView({ behavior: "smooth" }) }, t("latest"));
  const finder = h("div", { class: "finder" }, top,
    h("div", { class: "desk" }, h("div", { class: "bar" }, h("span", {}, longDay(iso(new Date()), { day: "numeric", month: "long" })), mode), stage, says),
    h("div", { class: "controls" }, low, h("button", { onclick: () => files.click() }, t("upload")), shutter, today), files);
  const view = h("section", { class: "capture", "data-wide": "1" },
    finder, side);
  drawBook();
  drawLast();

  // Pages already checked when this screen opened need no message.
  let told = null;
  const warn = (recent) => {
    const checked = recent.flatMap((c) => c.pages).filter((p) => p.ready);
    const fresh = checked.filter((p) => told && !told.has(p.id) && incomplete(p));
    if (fresh.length) {
      toast(t(`whole_${fresh[0].whole}`));
      navigator.vibrate?.([80, 60, 80]);
    }
    told = new Set([...(told ?? []), ...checked.map((p) => p.id)]);
  };

  let newest = null;
  let urls = [];
  const update = async () => {
    const waiting = [...outgoing];
    let recent = [];
    recent = await api("GET", "recent", null, { refresh: true }).then((list) => { warn(list); return list; }).catch(() => []);
    const refused = last && waiting.find((p) => p.id === last.id)?.error;
    if (last) last = { ...last, error: refused };
    const mine = last && recent.find((c) => c.client === last.id);
    if (mine) last = { ...last, pages: mine.pages, failed: mine.job === "failed" && !mine.pages.length };
    drawLast();
    if (recent[0] && recent[0].id !== newest) {
      newest = recent[0].id;
      const day = iso(new Date());
      api("GET", `times?from=${seconds(day)}&to=${seconds(plusDays(day, 1))}`).then((times) => { today.textContent = times.length ? t("n_today", { n: times.length }) : t("latest"); }).catch(() => {});
    }
    urls.forEach((u) => URL.revokeObjectURL(u));
    urls = [];
    const notes = [];
    if (state.open && !active().length) notes.push(t("no_notebooks_yet"));
    if (state.problem?.startsWith("ollama")) notes.push(problem(state.problem));
    notice.replaceChildren(...notes.map((n) => h("p", { class: "notice" }, n)),
      ...(state.waiting > 1 ? [h("p", { class: "muted" }, t("waiting_n", { n: state.waiting }))] : []),
      ...(state.problem || state.failed ? [h("button", { onclick: act(async () => { await api("POST", "retry"); await tick(); }) }, t("retry"))] : []));
    const local = waiting.reverse().slice(0, 12).map((p) => {
      const url = URL.createObjectURL(p.blob);
      urls.push(url);
      const preview = h("img", { src: url, alt: "" });
      // Browsers can't show a PDF, and most no HEIC.
      preview.onerror = () => preview.replaceWith(h("i", { class: "blank" }));
      return h("div", { class: "shot" }, preview,
        h("span", { class: p.error ? "bad" : "" }, p.error ? t(`e_${p.error}`) : t("on_way")),
        p.error === "not_sent" && h("button", { class: "quiet", onclick: () => { delete p.error; update(); sendWaiting(); } }, t("try_again")),
        p.error && h("button", { class: "quiet", onclick: () => { outgoing = outgoing.filter((o) => o !== p); update(); } }, t("remove")));
    });
    sentPages = recent.flatMap((c) => c.pages.map((p) => p.id));
    const sent = recent.flatMap((c) => {
      const label = c.job === "failed" ? h("span", { class: "bad" }, t(c.error === "unreadable_photo" ? "e_unreadable_photo" : "job_failed")) : h("span", {}, t("processing"));
      return c.pages.length ? c.pages.map((p) => shot(p, label.cloneNode(true))) : [h("div", { class: "shot" }, h("i", { class: "blank" }), label, c.job === "failed" && deleteButton(`captures/${c.id}`, async () => { await tick(); update(); }))];
    });
    const all = [...local, ...sent];
    list.replaceChildren(...(all.length ? all : [h("p", { class: "muted" }, t("nothing_yet"))]));
  };
  view.addEventListener("shown", () => {
    startCamera();
    refresh = update;
    update();
  });
  return view;
}

const incomplete = (p) => p.whole === "cut" || p.whole === "unclear";

function shot(p, label) {
  let where = label;
  if (p.state === "filed") where = tag(pageLabel(p), p.check ? "unsure" : "");
  if (p.state === "review") where = h("span", { class: "bad" }, t("review"));
  if (p.state === "unsorted") where = h("span", {}, t("q_unsorted"));
  if (p.state === "discarded") where = h("span", {}, t("hidden_duplicate"));
  return h("a", { class: "shot", href: `#/page/${p.id}` },
    p.ready ? h("img", { src: imageUrl(p.id, "thumb"), alt: "", loading: "lazy" }) : h("i", { class: "blank" }), where,
    p.ready && incomplete(p) && h("span", { class: "bad" }, t(`whole_${p.whole}_short`)),
    p.ready && p.whole === "yes" && h("span", { class: "good" }, t("whole_yes")));
}

/** Why Ollama didn't read, and when it is asked again. */
function problem(key) {
  const next = new Date((state.next_try ?? 0) * 1000);
  if (next <= new Date()) return t(`problem_${key}`);
  return `${t(`problem_${key}`)} ${t("next_try", { time: next.toLocaleTimeString(language(), { hour: "2-digit", minute: "2-digit" }) })}`;
}

/** Move a page or photo to the trash. It can be put back, so nothing is asked. */
function deleteButton(path, done, words = "delete_photo") {
  return h("button", { class: "quiet bad", onclick: act(async () => {
    await api("DELETE", path);
    toast(t("trashed"));
    await done();
  }) }, t(words));
}

// ---------- choosing and filing ----------

/** Covers that come with the app: the colors of the title, its banner and the elastic band. */
const ART = [
  { name: "garden", title: "#1f4a32", banner: "#f7f1e2", band: "#1a2f22", tab: "#1f4a32" },
  { name: "work", title: "#16365c", banner: "#f4f0e6", band: "#d9583f", tab: "#b2402a" },
  { name: "ideas", title: "#ffffff", banner: "#1d3560", band: "#1d3560", tab: "#1d3560" },
  { name: "taipei", title: "#8c2f1d", banner: "#fbe9d6", band: "#8c2f1d", tab: "#8c2f1d" },
  { name: "recipes", title: "#a5350f", banner: "#fffaf0", band: "#2d4a2c", tab: "#8a5a12" },
  { name: "night", title: "#f3e9ff", banner: "#131f4d", band: "#c9b8e8", tab: "#4b3f86" },
  { name: "fuji", title: "#8c2f1d", banner: "#fbf0d8", band: "#8c2f1d", tab: "#8c2f1d" },
  { name: "cranes", title: "#1f4d49", banner: "#f7ecd2", band: "#b8893b", tab: "#2f625d" },
  { name: "blossom", title: "#8a3a55", banner: "#fdf3f2", band: "#8a3a55", tab: "#8a3a55" },
  { name: "bamboo", title: "#211d1d", banner: "#fbf7ea", band: "#211d1d", tab: "#4a4540" },
  { name: "koi", title: "#0f4147", banner: "#fbf3e6", band: "#d9532c", tab: "#0f4147" },
  { name: "harbor", title: "#fbe3c4", banner: "#4a1f2e", band: "#c2452a", tab: "#8f3322" },
  { name: "desert", title: "#9a3b22", banner: "#fdeadb", band: "#2f6a4b", tab: "#a5432a" },
  { name: "pines", title: "#1f4644", banner: "#f1f4ec", band: "#1f4644", tab: "#2f5c59" },
  { name: "maple", title: "#f8d9a0", banner: "#3b1626", band: "#c5402a", tab: "#7a2436" },
  { name: "snow", title: "#17386b", banner: "#f3f7fb", band: "#17386b", tab: "#1f4a86" },
  { name: "mushrooms", title: "#3a3521", banner: "#f4ecd6", band: "#8a5a32", tab: "#5a4f2c" },
  { name: "meadow", title: "#a32a1c", banner: "#fff7d9", band: "#2f5a34", tab: "#a32a1c" },
  { name: "reef", title: "#0f5a63", banner: "#fdf2e8", band: "#d9583f", tab: "#0f5a63" },
  { name: "whale", title: "#e6eef7", banner: "#14294d", band: "#8fb0d4", tab: "#1f3d6b" },
  { name: "planets", title: "#fbe9cf", banner: "#10161f", band: "#d9683a", tab: "#23384a" },
  { name: "shapes", title: "#1d1b1a", banner: "#f6eedd", band: "#c22a1e", tab: "#1f4790" },
  { name: "terrazzo", title: "#35453d", banner: "#fbf7f0", band: "#a8743a", tab: "#4d6257" },
  { name: "porcelain", title: "#1b3a7a", banner: "#f7fafc", band: "#1b3a7a", tab: "#1b3a7a" },
  { name: "tea", title: "#7a2f1c", banner: "#f8ecd8", band: "#21402f", tab: "#21402f" },
  { name: "cats", title: "#211d1d", banner: "#fff4d6", band: "#211d1d", tab: "#7d5506" },
];
/** Notebooks without a choice take one of the first covers, so more covers don't change them. */
const CLASSIC = 6;
/** The colors for the user's own picture, until others are chosen. */
const OWN = { name: "own", title: "#211d1d", banner: "#fbf7ea", band: "#211d1d", tab: "#5a4636" };
const TITLES = [["#8c2f1d", "red"], ["#8a5a12", "ochre"], ["#1f4a32", "green"], ["#16365c", "blue"], ["#4b3f86", "violet"], ["#211d1d", "black"], ["#ffffff", "white"]];
const BANNERS = [["#fbf7ea", "ivory"], ["#fbe9d6", "peach"], ["#e3ecd9", "pale_green"], ["#dfe8f1", "pale_blue"], ["#1d3560", "blue"], ["#8c2f1d", "red"], ["#211d1d", "black"]];

/** How light a color looks, and how well two can be told apart: 1 is not at all, 21 is black on white. */
function brightness(color) {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(color.slice(i, i + 2), 16) / 255).map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrast(a, b) {
  const [dark, light] = [brightness(a), brightness(b)].sort((x, y) => x - y);
  return (light + 0.05) / (dark + 0.05);
}

/** The picture and colors of a notebook. Without a choice, those next to each other look different. */
function artOf(n) {
  const { art, title, banner } = n.style ?? {};
  const own = art === "own" && n.cover;
  const base = own ? OWN : ART.find((a) => a.name === art) ?? ART[((n.code.charCodeAt(0) - 65) * 99 + Number(n.code.slice(1)) - 1) % CLASSIC];
  const ownPicture = own && (n.picture?.face ?? `/api/notebooks/${n.id}/cover?${n.cover}`);
  const ownWide = own && (n.picture?.wide ?? (n.banner ? `/api/notebooks/${n.id}/banner?${n.banner}` : ownPicture));
  const look = { ...base, title: title ?? base.title, banner: banner ?? base.banner, face: ownPicture || `/art/${base.name}.webp`, wide: ownWide || `/art/${base.name}-wide.webp` };
  // White words must be readable on the tab.
  if (title || banner) look.tab = [look.title, look.banner].find((c) => contrast(c, "#ffffff") >= 4.5) ?? base.tab;
  return look;
}
const colors = ({ title, banner, band, tab }) => ({ title, banner, band, tab });
/** The notebook of a page with its color, and the page number. */
function bookTag(p) {
  const n = state.notebooks.find((n) => n.code === p.code);
  if (!n) return tag(pageLabel(p), p.check ? "unsure" : "");
  return look(h("span", { class: `book-tag ${p.check ? "unsure" : ""}`, title: pageLabel(p) }, h("b", {}, n.title || n.code), p.number && h("span", {}, t("page_at", { n: numberOf(p) }))), colors(artOf(n)));
}
const countPages = (n) => t(n === 1 ? "page_1" : "pages_n", { n });

function cover(n) {
  const art = artOf(n);
  return look(h("span", { class: "cover" }, h("span", { class: "face" },
    h("img", { src: art.face, alt: "", loading: "lazy" }),
    h("strong", {}, h("span", {}, n.title || n.code)), h("span", { class: "foot" }, h("span", {}, n.code), h("span", {}, countPages(n.pages))))), colors(art));
}

function covers(list, choose) {
  return h("div", { class: "covers" }, list.map((n) => h("button", { type: "button", onclick: act(() => choose(n)) }, cover(n))));
}

/** An open notebook: its picture above and below, a left and a right page, and the other notebooks as tabs. */
/** Make the letters of a long title smaller, first on one line and then on two. The buttons beside it stay free. */
function fitTitle(frame) {
  const plate = frame.querySelector(".plate");
  const words = plate?.querySelector("a") ?? plate;
  if (!plate?.offsetWidth) return;
  const chips = frame.querySelector(".chips");
  const beside = chips?.offsetWidth && getComputedStyle(chips).position === "absolute";
  plate.style.maxWidth = beside ? `${Math.max(160, chips.getBoundingClientRect().left - plate.getBoundingClientRect().left - 24)}px` : "";
  plate.style.fontSize = "";
  const full = parseFloat(getComputedStyle(plate).fontSize);
  // Words are only broken when nothing else helps.
  words.style.overflowWrap = "normal";
  const fits = (lines, size) => {
    words.style.webkitLineClamp = String(lines);
    plate.style.fontSize = `${size}px`;
    return words.scrollHeight <= words.clientHeight + 1 && words.scrollWidth <= words.clientWidth + 1;
  };
  for (let size = full; size >= 20; size--) if (fits(1, size)) return;
  for (let size = Math.min(full, 26); size >= 14; size--) if (fits(2, size)) return;
  words.style.overflowWrap = "";
}

function keepTitleFitting(frame) {
  const watch = new ResizeObserver(() => fitTitle(frame));
  watch.observe(frame);
  const chips = frame.querySelector(".chips");
  if (chips) watch.observe(chips);
}

const bookTabs = (books, n) => h("nav", { class: "tabs", "aria-label": t("notebooks") }, books.slice(0, 10).map((other) =>
  look(h("a", { href: `#/notebook/${other.id}`, "aria-current": other.id === n?.id ? "true" : null }, h("span", {}, other.title || other.code)), colors(artOf(other)))));

function book(n, chips, left, right, extra = "") {
  const art = n && artOf(n);
  const picture = () => h("img", { class: "banner-art", src: art.wide, alt: "" });
  const frame = h("div", { class: "frame" },
    n && h("header", { class: "banner" }, picture(), h("h1", { class: "plate" }, h("a", { href: `#/notebook/${n.id}`, title: n.title || n.code }, n.title || n.code)),
      h("a", { class: "round phone", href: "#/notebooks", "aria-label": t("notebooks") }, icon("back")), moreButton()),
    n && chips.some(Boolean) && h("div", { class: "chips for-menu" }, chips),
    h("div", { class: "leaves" }, h("div", { class: "leaf left" }, left), h("div", { class: "leaf right" }, right)),
    n && h("div", { class: "banner low", "aria-hidden": "true" }, picture()));
  if (n) {
    look(frame, colors(art));
    keepTitleFitting(frame);
  }
  const tabs = n && active().length > 1 && bookTabs(active(), n);
  return h("section", { class: `book ${extra}`, "data-wide": "1" }, frame, tabs);
}

const numberInput = (value) =>
  h("input", { type: "number", name: "number", min: "1", max: "9999", inputmode: "numeric", value: value ? String(value) : null, placeholder: t("at_the_back") });

/** File a page. If its number is taken, show both photos and ask. */
async function fileAs(id, notebookId, number, done) {
  const answer = await api("POST", `versions/${id}/file`, { notebook: notebookId, number: number || null });
  if (!answer.taken) return done();
  const box = dialog(t("q_taken", { n: number }), taken(id, answer.taken, notebookId, number, () => { box.close(); done(); }));
}

/** The picture of a page, or a link to it if it is a typed note. */
const photoOf = (id) => h("img", { src: imageUrl(id, "color"), alt: "", onerror: (e) => e.currentTarget.replaceWith(h("a", { href: `#/page/${id}` }, t("typed_note"))) });

function taken(id, existing, notebookId, number, done) {
  const other = numberInput(null);
  other.required = true;
  return h("div", { class: "stack" },
    h("div", { class: "pair" },
      h("figure", {}, photoOf(existing), h("figcaption", {}, t("already_there"))),
      h("figure", {}, photoOf(id), h("figcaption", {}, t("new_photo")))),
    h("div", { class: "actions" },
      h("button", { class: "primary", onclick: act(async () => { await api("POST", `versions/${id}/file`, { notebook: notebookId, number, keep_both: true }); done(); }) }, t("keep_both")),
      h("button", { onclick: act(async () => { await api("POST", `versions/${id}/file`, { notebook: notebookId, number, new_version: true }); done(); }) }, t("as_version")),
      h("button", { onclick: act(async () => { await api("POST", `versions/${id}/discard`); done(); }) }, t("as_duplicate"))),
    h("form", { class: "inline", onsubmit: act(() => fileAs(id, notebookId, Number(other.value), done)) }, other, h("button", {}, t("change_number"))));
}

function chooseNotebook(id, number, done) {
  const input = numberInput(number);
  const box = dialog(t("choose_notebook"), field(t("page_number"), input),
    covers(active(), (n) => fileAs(id, n.id, Number(input.value), () => { box.close(); done(); })));
}

// ---------- review ----------

async function review() {
  const [list] = await Promise.all([api("GET", "review"), loadNotebooks()]);
  if (!list.length) return h("section", {}, h("h1", {}, t("review")), h("div", { class: "empty" }, h("h2", {}, t("review_empty")), h("p", {}, t("review_empty_sub"))));
  const box = follow(h("div", { class: "stack to-sort" }), () => list.map((p) => p.id));
  // The server sends the oldest first.
  const ascending = () => liked("up-review", "1") === "1";
  const direction = h("button", { type: "button", onclick: () => { like("up-review", ascending() ? "0" : "1"); list.reverse(); draw(); } });
  if (!ascending()) list.reverse();
  const count = h("p", { class: "muted", role: "status" });
  const gone = (p) => { list.splice(list.indexOf(p), 1); count.textContent = countPages(list.length); };
  const view = h("section", {}, h("div", { class: "head" }, h("h1", {}, t("review")), layoutChoice("review", () => draw())), h("div", { class: "head" }, count, direction), box);
  const draw = () => {
    const thumbs = liked("layout-review", "list") === "thumbs";
    if (thumbs) view.dataset.wide = "1";
    else delete view.dataset.wide;
    main.className = thumbs ? "wide" : "";
    direction.replaceChildren(icon(ascending() ? "up" : "down"), t(ascending() ? "oldest_first" : "newest_first"));
    count.textContent = countPages(list.length);
    const day = (p) => longDay(iso(new Date(p.created * 1000)), { day: "numeric", month: "short" });
    box.replaceChildren(...(thumbs ? [h("div", { class: "tiles" }, list.map((p) => tile({ ...p, check: false }, whatToDo(p), day(p))))] : list.map((p) => question(p, gone))));
  };
  draw();
  return view;
}

/** What the user is asked about a page, in a few words. */
function whatToDo(p) {
  const q = p.question ?? {};
  if (p.state === "filed") return `${pageLabel(p)}?`;
  if (q.kind === "taken") return t("q_taken", { n: q.number });
  if (q.kind === "new") return t("q_new", { code: q.code });
  return t(q.kind === "which" ? "q_which" : "q_unsorted");
}

function question(p, gone) {
  const card = h("article", { class: "question" });
  const done = async () => {
    card.remove();
    gone(p);
    await tick();
    if (!main.querySelector(".question")) show();
  };
  const body = ask(p, done);
  if (p.question?.kind !== "taken" || p.state === "filed") card.append(h("a", { class: "photo", href: `#/page/${p.id}` }, p.ready ? h("img", { src: imageUrl(p.id, "color"), alt: "", loading: "lazy" }) : p.typed && thumb(p)));
  card.append(body);
  return card;
}

/** Ask where a page belongs. */
function ask(p, done, deleted = done) {
  const q = p.question ?? {};
  const candidates = (q.candidates ?? []).map(notebook).filter(Boolean);
  const other = h("button", { onclick: () => chooseNotebook(p.id, q.number ?? p.number, done) }, t("other_notebook"));
  const later = h("button", { class: "quiet", onclick: act(async () => { await api("POST", `versions/${p.id}/unsort`); done(); }) }, t("later"));
  const remove = p.state === "filed" ? null : deleteButton(`versions/${p.id}`, deleted);
  const body = h("div", { class: "stack" });

  if (p.state === "filed") {
    add(body, h("h2", {}, t("q_check", { code: pageLabel(p) })), h("p", {}, t("q_check_sub")), reasons(p),
      h("div", { class: "actions" }, h("button", { class: "primary", onclick: act(async () => { await api("POST", `versions/${p.id}/confirm`); done(); }) }, t("yes_right")), other));
  } else if (q.kind === "taken" && candidates.length) {
    add(body, h("h2", {}, tag(candidates[0].code), " ", t("q_taken", { n: q.number })), h("p", {}, t(q.alike ? "q_taken_alike" : "q_taken_other")),
      taken(p.id, q.existing, candidates[0].id, q.number, done), h("div", { class: "actions" }, other, later, remove));
  } else if (q.kind === "new") {
    add(body, h("h2", {}, t("q_new", { code: q.code })), h("p", {}, t("q_new_sub")),
      h("div", { class: "actions" }, h("button", { class: "primary", onclick: () => notebookForm({ code: q.code }) }, t("register", { code: q.code })), other, later, remove));
  } else {
    const which = q.kind === "which";
    const number = numberInput(q.number);
    add(body, h("h2", {}, t(which ? "q_which" : "q_unsorted")), which ? null : h("p", {}, t("q_unsorted_sub")), reasons(p));
    if (candidates.length) {
      add(body, field(t("page_number"), number), covers(candidates, (n) => fileAs(p.id, n.id, Number(number.value), done)));
    }
    add(body, h("div", { class: "actions" }, other, which ? later : null, remove));
  }
  return body;
}

function reasons(p) {
  return h("ul", { class: "reasons" }, (p.reasons ?? []).map((r) => h("li", {}, t(`r_${r.key}`, { d: r.detail }))));
}

// ---------- notebooks ----------

async function shelf() {
  await loadNotebooks();
  const add = h("button", { class: "add", "aria-label": t("add_notebook"), onclick: () => notebookForm({}) }, icon("plus"), h("span", {}, t("add_notebook")));
  const gear = h("a", { class: "round narrow", href: "#/settings", "aria-label": t("settings") }, icon("settings"));
  if (!state.notebooks.length) {
    add.className = "primary";
    return h("section", {}, h("div", { class: "head" }, h("h1", {}, t("your_notebooks")), gear), h("div", { class: "empty" }, h("h2", {}, t("shelf_empty")), h("p", {}, t("shelf_empty_sub")), add));
  }
  return h("section", { class: "wall", "data-wide": "1" }, h("div", { class: "head" }, h("h1", {}, t("your_notebooks")), h("div", { class: "actions" }, add, gear)),
    h("div", { class: "covers shelf" }, state.notebooks.map((n) => h("a", { href: `#/notebook/${n.id}`, class: n.archived ? "old" : "" }, cover(n), n.archived && h("small", {}, t("archived"))))),
    await lastDay());
}

/** The newest day with pages. */
async function lastDay() {
  const last = Math.max(0, ...state.notebooks.map((n) => n.last ?? 0));
  if (!last) return null;
  const day = iso(new Date(last * 1000));
  const { pages } = await api("POST", "search", { query: "", from: seconds(day), to: seconds(plusDays(day, 1)) });
  const today = day === iso(new Date());
  return h("div", { class: "last-day" },
    h("div", { class: "when" }, h("h2", {}, today ? t("today") : longDay(day, { weekday: "long" })), h("span", { class: "muted" }, longDay(day, { day: "numeric", month: "long", year: day.slice(0, 4) === iso(new Date()).slice(0, 4) ? undefined : "numeric" })),
      h("a", { href: "#/days", onclick: () => seeks.delete(0) }, t("all_days"))),
    follow(h("div", { class: "entries" }, pages.slice(0, 3).map((p) => entry(p, { time: true, book: true }))), () => pages.map((p) => p.id)));
}

/** Register a notebook, or change an existing one: its title, colors and cover. */
function notebookForm({ id, code, title = "", style, cover: file, banner, pages = 0 }) {
  const n = { id, code: code ?? state.next, title, pages, cover: file, picture: null, style: { art: null, title: null, banner: null, ...style } };
  // The user's own pictures: the one in use, and those chosen or painted just now with their files.
  const owns = [];
  if (file) {
    const { face, wide } = artOf({ id, code: n.code, cover: file, banner, style: { art: "own" } });
    owns.push({ face, wide });
  }
  n.picture = owns[0] ?? null;
  let sent = null;
  const save = act(async (event) => {
    const form = new FormData(event.target);
    // Kept across attempts, so a failed photo doesn't register a second notebook.
    id ??= (await api("POST", "notebooks", { title: n.title, code: code ?? null })).id;
    const mine = n.picture;
    if (mine?.file && n.style.art === "own" && sent !== mine) {
      await api("PUT", `notebooks/${id}/cover?cut=${!mine.painted && cut.checked}`, mine.file);
      if (mine.painted) await api("PUT", `notebooks/${id}/banner`, mine.painted);
      sent = mine;
    }
    await api("PATCH", `notebooks/${id}`, { title: n.title, style: n.style });
    if (form.get("inside")?.size) await api("PUT", `notebooks/${id}/inside`, form.get("inside"));
    box.close();
    await tick();
    show();
  });

  const shown = h("div", { class: "design-preview" });
  const poor = h("p", { class: "notice", role: "status", hidden: true }, t("hard_to_read"));
  const draw = () => {
    const art = artOf(n);
    shown.replaceChildren(cover(n), look(h("div", { class: "banner", "aria-hidden": "true" }, h("img", { class: "banner-art", src: art.wide, alt: "" }), h("span", { class: "plate" }, n.title || n.code)), colors(art)));
    poor.hidden = contrast(art.title, art.banner) >= 3;
    for (const b of pictures.children) b.setAttribute("aria-pressed", String(b.dataset.art === art.name && (art.name !== "own" || b.picture === n.picture)));
    cutting.hidden = art.name !== "own" || !n.picture?.file || Boolean(n.picture.painted);
    for (const row of [titles, banners]) row.update(art);
  };

  const row = (part, choices) => {
    const pick = (value) => { n.style[part] = value; draw(); };
    const other = h("input", { type: "color", "aria-label": t("other_color"), title: t("other_color"), oninput: (e) => pick(e.target.value) });
    const auto = h("button", { type: "button", class: "auto", onclick: () => pick(null) }, t("as_picture"));
    const swatches = choices.map(([value, name]) => look(h("button", { type: "button", class: "swatch", "aria-label": t(`color_${name}`), title: t(`color_${name}`), onclick: () => pick(value) }), { swatch: value }));
    const el = h("div", { class: "swatches", role: "group", "aria-label": t(`${part}_color`) }, auto, swatches, other);
    el.update = (art) => {
      auto.setAttribute("aria-pressed", String(!n.style[part]));
      swatches.forEach((s, i) => s.setAttribute("aria-pressed", String(n.style[part] === choices[i][0])));
      other.value = art[part];
      other.classList.toggle("on", Boolean(n.style[part]) && !choices.some(([value]) => value === n.style[part]));
    };
    return el;
  };
  const titles = row("title", TITLES);
  const banners = row("banner", BANNERS);

  const choose = (art) => { n.style.art = art; draw(); };
  const pictureButton = (art, src) => h("button", { type: "button", "data-art": art, "aria-label": t(`art_${art}`), title: t(`art_${art}`), onclick: () => choose(art) }, h("img", { src, alt: "" }));
  const ownButton = (picture) => {
    const b = pictureButton("own", picture.face);
    b.picture = picture;
    b.addEventListener("click", () => { n.picture = picture; draw(); });
    return b;
  };
  /** A new picture stands first and is chosen at once. */
  const addOwn = (picture) => {
    owns.push(picture);
    n.picture = picture;
    n.cover = "new";
    pictures.prepend(ownButton(picture));
    choose("own");
  };
  // A wide picture chosen together with another one is its banner.
  const upload = h("input", { type: "file", accept: PHOTOS, multiple: true, hidden: true, onchange: async () => {
    const files = [...upload.files].slice(0, 2);
    upload.value = "";
    const shape = (file) => createImageBitmap(file).then((b) => b.width / b.height, () => 0);
    const shapes = await Promise.all(files.map(shape));
    const wide = files.length === 2 ? files[shapes[0] > shapes[1] ? 0 : 1] : null;
    const banner = wide && Math.max(...shapes) > 2 ? wide : null;
    const file = files.find((f) => f !== banner);
    if (!file) return;
    const face = URL.createObjectURL(file);
    addOwn({ face, wide: banner ? URL.createObjectURL(banner) : face, file, painted: banner });
  } });
  const cut = h("input", { type: "checkbox" });
  const cutting = h("label", { class: "check" }, cut, h("span", {}, t("cut_cover")));
  const pictures = h("div", { class: "pictures", role: "group", "aria-label": t("cover_picture") }, owns.map(ownButton), ART.map((a) => pictureButton(a.name, `/art/${a.name}.webp`)));

  // Painting goes on while the user chooses colors, and also when this is closed.
  const wish = h("textarea", { rows: "2", maxlength: "600", placeholder: t("paint_hint"), "aria-label": t("paint_new") });
  const paintSays = h("p", { class: "muted", role: "status" }, t("paint_help"));
  const paintButton = h("button", { type: "button" }, t("paint"));
  const painting = (on) => { paintButton.disabled = on; paintButton.textContent = t(on ? "painting" : "paint"); };
  let shownPainting = null;
  const watchPainting = async (started) => {
    let job;
    do {
      job = await api("GET", "paint", null, { refresh: true }).catch(() => null);
      if (!box.open || !job) return painting(false);
      const busy = job.state === "waiting" || job.state === "painting";
      painting(busy);
      if (!busy) break;
      paintSays.textContent = t(job.state === "waiting" ? "paint_waits" : "paint_works");
      await new Promise((done) => setTimeout(done, 1500));
    } while (box.open);
    if (job.state === "failed" && started) paintSays.textContent = t(`e_${job.error}`);
    if (job.state !== "done" || shownPainting === job.id) return;
    const [face, wide] = await Promise.all(["cover", "banner"].map((which) => fetch(`/api/paint/${job.id}/${which}`).then((r) => (r.ok ? r.blob() : null)).catch(() => null)));
    if (!box.open || !face || !wide) return;
    shownPainting = job.id;
    const picture = { face: URL.createObjectURL(face), wide: URL.createObjectURL(wide), file: face, painted: wide };
    paintSays.textContent = t("paint_done");
    if (started) return addOwn(picture);
    // Painted before: offered, but nothing is changed.
    owns.push(picture);
    const b = ownButton(picture);
    b.addEventListener("click", () => { n.cover ??= "new"; draw(); });
    pictures.prepend(b);
    draw();
  };
  paintButton.addEventListener("click", async () => {
    if (!wish.value.trim()) return wish.focus();
    painting(true);
    try {
      await api("POST", "paint", { text: wish.value });
      await watchPainting(true);
    } catch (e) {
      painting(false);
      paintSays.textContent = e instanceof ApiError ? e.message : t("e_internal");
    }
  });

  // On a phone one part at a time, under the preview.
  const part = (name, ...content) => h("div", { class: "part", "data-part": name }, content);
  const inside = h("input", { type: "file", name: "inside", accept: PHOTOS, hidden: true, onchange: () => { insideName.textContent = inside.files[0]?.name ?? ""; } });
  const insideName = h("span", { class: "muted" });
  const box = dialog(id ? t("design_cover") : t("add_notebook"), h("form", { class: "design", onsubmit: save },
    h("div", { class: "design-top" }, shown,
      h("div", { class: "phone" }, segments(t("design_cover"), ["title", "picture", "paint", "colors"].map((name) => [name, t(`part_${name}`)]), id ? "picture" : "title", (name) => { box.dataset.part = name; box.scrollTo(0, 0); }))),
    h("div", { class: "stack" },
      !id && part("title", h("div", { class: "newcode" }, h("p", {}, t("next_code")), tag(n.code, "huge"))),
      part("title", field(t("title_on_banner"), h("input", { value: title, maxlength: "120", placeholder: t("title_hint"), autocomplete: "off", oninput: (e) => { n.title = e.target.value.trim(); draw(); } }))),
      part("picture", h("span", {}, t("cover_picture")), h("button", { type: "button", onclick: () => upload.click() }, icon("plus"), t("my_picture")), upload, cutting, pictures),
      part("paint", h("span", {}, t("paint_new")), wish, h("div", { class: "painter" }, paintButton, paintSays)),
      part("colors", h("span", {}, t("title_color")), titles),
      part("colors", h("span", {}, t("banner_color")), banners), poor,
      part("title", h("span", {}, t("inside_photo")), h("div", { class: "painter" }, h("button", { type: "button", onclick: () => inside.click() }, t("choose_photo")), insideName), inside, h("small", {}, t("inside_help"))),
      h("div", { class: "saving" }, h("button", { class: "primary" }, t("save"))))));
  box.dataset.part = id ? "picture" : "title";
  box.classList.add("designer");
  box.addEventListener("close", () => owns.forEach((p) => p.file && [p.face, p.wide].forEach((url) => URL.revokeObjectURL(url))));
  draw();
  watchPainting(false);
}

async function notebookPages(id) {
  const [{ pages, missing }] = await Promise.all([api("GET", `notebooks/${id}`), loadNotebooks()]);
  const n = notebook(id);
  const ranges = missing.map(([a, b]) => (a === b ? a : `${a}–${b}`)).join(", ");
  const find = finder(id);
  const chips = [
    h("button", { onclick: () => notebookForm(n) }, t("design_cover")),
    !n.archived && h("a", { class: "button", href: `#/write/${id}` }, t("write_note")),
    !n.archived && h("a", { class: "button", href: `#/draw/${id}` }, t("draw_sheet")),
    pages.length > 0 && h("button", { onclick: () => find.choose(new Set()) }, t("choose_pages")),
    pages.length > 0 && h("button", { onclick: () => exportPages({ notebook: id }, pages.length, `${n.code} ${n.title}`.trim()) }, t("export")),
  ];
  // On a phone the other buttons are in the menu.
  const making = !n.archived && h("div", { class: "making phone" }, h("a", { class: "button", href: `#/write/${id}` }, icon("text"), t("write_note")), h("a", { class: "button", href: `#/draw/${id}` }, icon("pen"), t("draw_sheet")));
  const notes = h("div", { class: "stack notes" },
    h("p", { class: "note" }, tag(n.code), " ", countPages(pages.length), ranges && `. ${t("missing", { list: ranges })}`),
    !n.paper && !(pages.length && pages.every((p) => p.typed || p.ink)) && h("p", { class: "notice" }, t("paper_missing")), readingNow(),
    h("div", { class: "actions for-menu" },
      pages.length > 0 && !n.archived && h("a", { class: "button quiet", href: `#/import/${id}` }, t("import")),
      pages.length > 0 && h("button", { class: "quiet", onclick: act(() => readAgain({ notebook: id })) }, t("read_notebook")),
      h("button", { class: "quiet", onclick: act(async () => { await api("PATCH", `notebooks/${id}`, { archived: !n.archived }); show(); }) }, t(n.archived ? "unarchive" : "archive"))));
  const view = pages.length
    ? book(n, chips, [wideScreen.matches && find.controls, notes], [making, find.tools, find.bar, find.top, !wideScreen.matches && find.controls, find.list])
    : book(n, chips, notes, h("div", { class: "empty" }, h("h2", {}, t("notebook_empty")), !n.archived && h("button", { class: "primary", onclick: () => { batch = n; location.hash = "#/capture"; } }, t("capture_into")), !n.archived && h("div", { class: "actions" }, h("a", { class: "button", href: `#/write/${id}` }, t("write_note")), h("a", { class: "button", href: `#/draw/${id}` }, t("draw_sheet")), h("a", { class: "button", href: `#/import/${id}` }, t("import")))));
  if (pages.length) view.addEventListener("shown", find.start);
  return view;
}

// ---------- reading again ----------

function duration(seconds) {
  if (seconds < 60) return t("under_minute");
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return t(minutes === 1 ? "minute_1" : "minutes_n", { n: minutes });
  return t("hours_n", { h: Math.floor(minutes / 60), n: minutes % 60 });
}

/** Say how much there is to do and how long it takes, then ask. */
async function readAgain(which, done) {
  const plan = await api("POST", "read", { ...which, start: false });
  const box = dialog(t("read_again"),
    h("p", {}, plan.pages ? t(plan.pages === 1 ? "again_1" : "again_n", { n: plan.pages }) : t("again_none")),
    plan.pages > 0 && h("p", {}, h("strong", {}, t("again_time", { time: duration(plan.seconds + state.reading_seconds) })), " ", t(plan.measured ? "again_measured" : "again_guess")),
    plan.corrected > 0 && h("p", {}, t(plan.corrected === 1 ? "again_corrected_1" : "again_corrected_n", { n: plan.corrected })),
    plan.pages > 0 && h("p", { class: "muted" }, t("again_help")),
    plan.pages > 0 && h("button", { class: "primary", onclick: act(async () => {
      await api("POST", "read", { ...which, start: true });
      box.close();
      await tick();
      done?.();
    }) }, t("again_start")));
}

/** What is being read now. Updated by `drawReading` with every tick. */
const readingNow = () => h("div", { class: "reading" });
function drawReading() {
  for (const box of document.querySelectorAll(".reading")) {
    box.replaceChildren(...(state.open && state.reading > 0 ? [h("div", { class: "notice progress" },
      h("p", { role: "status" }, t(state.reading === 1 ? "reading_1" : "reading_n", { n: state.reading }), " ",
        state.problem ? t(`problem_${state.problem}`) : t("time_left", { time: duration(state.reading_seconds) })),
      state.again > 0 && h("button", { onclick: act(async () => { await api("POST", "read/stop"); await tick(); }) }, t("stop")))] : []));
  }
}

// ---------- export ----------

const FORMATS = ["scan", "vector", "text", "svg", "notes", "markdown", "docx"];

async function exportFile(which, format) {
  let answer;
  try {
    answer = await fetch("/api/export", { method: "POST", headers: { "x-inkognize": "1", "content-type": "application/json" }, body: JSON.stringify({ ...which, format }) });
  } catch {
    throw new ApiError("offline");
  }
  if (!answer.ok) throw new ApiError((await answer.json().catch(() => ({}))).error ?? "internal");
  return { blob: await answer.blob(), extension: answer.headers.get("x-extension") };
}

function exportPages(which, count, name) {
  const wait = h("p", { class: "muted", role: "status" });
  const save = (format) => act(async () => {
    wait.textContent = t("export_wait");
    try {
      const { blob, extension } = await exportFile(which, format);
      const link = h("a", { href: URL.createObjectURL(blob), download: `${name.replace(/[\\/:*?"<>|]/g, "-") || "Inkognize"}.${extension}` });
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 60_000);
      wait.textContent = t("saved");
    } catch (e) {
      wait.textContent = "";
      throw e;
    }
  });
  const result = h("div", { role: "status" });
  const toObsidian = act(async () => {
    result.replaceChildren(h("p", { class: "muted" }, t("export_wait")));
    try {
      const write = (again) => api("POST", "notes/write", { ...which, again });
      result.replaceChildren(notesReport(await write(false), () => write(true)));
    } catch (e) {
      result.replaceChildren();
      throw e;
    }
  });
  dialog(t("export"), h("p", {}, t(count === 1 ? "page_1" : "pages_n", { n: count })),
    h("div", { class: "stack formats" }, FORMATS.map((f) => h("button", { class: "row", onclick: save(f) }, t(`x_${f}`), h("small", {}, t(`x_${f}_help`)))),
      h("button", { class: "row", onclick: toObsidian }, t("x_obsidian"), h("small", {}, t("x_obsidian_help")))),
    result, wait, h("p", { class: "muted" }, t("export_plain")));
}

// ---------- Obsidian ----------

/** What was written, and which notes were left alone. `again` writes new files for those. */
function notesReport(report, again) {
  const box = h("div", { class: "stack" });
  const draw = (r) => {
    const counts = ["written", "updated", "same", "waiting", "gone", "failed"].filter((k) => r[k]);
    const names = (changed) => r.left.filter((l) => l.changed === changed).map((l) => l.label || t("q_unsorted")).join(", ");
    box.replaceChildren(
      ...counts.map((k) => h("p", { class: k === "failed" ? "bad" : k === "written" || k === "updated" ? "good" : "muted" }, t(`n_${k}`, { n: r[k] }))),
      ...(counts.length || r.left.length ? [] : [h("p", { class: "muted" }, t("n_nothing"))]),
      ...[[true, "n_changed"], [false, "n_missing"]].filter(([changed]) => names(changed)).map(([changed, key]) => h("p", { class: "notice" }, t(key, { list: names(changed) }))),
      ...(r.left.length ? [h("button", { type: "button", onclick: act(async () => draw(await again())) }, t("n_again"))] : []));
  };
  draw(report);
  return box;
}

function obsidianSettings() {
  const box = h("div", { class: "stack" });
  const draw = async () => {
    const { target, found, last } = await api("GET", "notes");
    const folder = h("input", { value: target.folder || found[0] || "", spellcheck: "false", autocomplete: "off", placeholder: t("obsidian_example") });
    const books = state.notebooks.map((n) => [n.id, h("input", { type: "checkbox", checked: target.notebooks.includes(n.id) }), `${n.code} ${n.title}`]);
    const auto = h("input", { type: "checkbox", checked: target.auto });
    const save = () => api("POST", "notes", { folder: folder.value, notebooks: books.filter(([, box]) => box.checked).map(([id]) => id), auto: auto.checked });
    const result = h("div", { role: "status" });
    const write = (again) => api("POST", "notes/write", { again });
    if (last?.report) result.append(notesReport(last.report, () => write(true)));
    else if (last?.problem) result.append(h("p", { class: "bad" }, t(`e_${last.problem}`)));
    const others = found.filter((path) => path !== folder.value);
    box.replaceChildren(h("h2", {}, t("obsidian")), h("p", {}, t("obsidian_help")), h("p", { class: "notice" }, t("obsidian_plain")),
      field(t("obsidian_folder"), folder, t("obsidian_folder_help")),
      ...others.map((path) => h("button", { type: "button", class: "quiet", onclick: () => { folder.value = path; } }, path)),
      h("fieldset", { class: "stack" }, h("legend", {}, t("obsidian_books")),
        ...books.map(([, input, name]) => h("label", { class: "check" }, input, h("span", {}, name)))),
      h("label", { class: "check" }, auto, h("span", {}, t("obsidian_auto"))),
      h("div", { class: "actions" },
        h("button", { type: "button", onclick: act(async () => { await save(); toast(t("saved")); }) }, t("save")),
        h("button", { type: "button", onclick: act(async () => {
          await save();
          result.replaceChildren(h("p", { class: "muted" }, t("export_wait")));
          try {
            result.replaceChildren(notesReport(await write(false), () => write(true)));
          } catch (e) {
            result.replaceChildren();
            throw e;
          }
        }) }, t("obsidian_write"))),
      result);
  };
  draw().catch(() => {});
  return box;
}

// ---------- days and search ----------

// Kept while the app is open, never in the address: that would put it in the browser's history.
// One for each notebook, and 0 for all of them.
const seeks = new Map();
function seekIn(id) {
  if (!seeks.has(id)) seeks.set(id, { words: "", from: "", to: "", todos: false, notebook: "", month: null, step: null, trail: [] });
  return seeks.get(id);
}
let lastWords = ""; // To mark them on the page that is opened next.

/** Midnight at the start of a day, in seconds. */
const seconds = (day) => fromIso(day).getTime() / 1000;
const longDay = (day, how) => fromIso(day).toLocaleDateString(language(), how);
/** Whether 3/4 is the third of April here, or the fourth of March. */
const dayFirst = new Intl.DateTimeFormat(navigator.language).formatToParts(new Date()).findIndex((p) => p.type === "day")
  < new Intl.DateTimeFormat(navigator.language).formatToParts(new Date()).findIndex((p) => p.type === "month");

const STEPS = ["year", "month", "week", "day"];
/** The first and last day of the year, month or week with this day. */
function periodOf(day, size) {
  const [y, m] = day.split("-").map(Number);
  if (size === "year") return { from: `${day.slice(0, 4)}-01-01`, to: `${day.slice(0, 4)}-12-31` };
  if (size === "month") return wholeMonth(y, m);
  return size === "week" ? wholeWeek(day) : { from: day, to: day };
}
/** A period in words: the large ones first, then those below. Nobody needs to be told the year it is now. */
function nameOf({ from, to }, size, today) {
  const year = from.slice(0, 4) === today.slice(0, 4) ? undefined : "numeric";
  if (size === "year") return [longDay(from, { year: "numeric" })];
  if (size === "month") return [longDay(from, { month: "long" }), longDay(from, { year: "numeric" })];
  if (size === "week") return [new Intl.DateTimeFormat(language(), { day: "numeric", month: "short", year }).formatRange(fromIso(from), fromIso(to))];
  return [String(Number(from.slice(8))), longDay(from, { weekday: "long" }), longDay(from, { month: "short", year })];
}

function spanOfDays(from, to) {
  const format = new Intl.DateTimeFormat(language(), { day: "numeric", month: "long", year: "numeric" });
  if (from && to) return from === to ? format.format(fromIso(from)) : format.formatRange(fromIso(from), fromIso(to));
  return t(from ? "since" : "up_to", { day: format.format(fromIso(from || to)) });
}

/** One page in a list. */
function entry(p, { time, date, book } = {}) {
  const opening = openingOf(p);
  const made = new Date(p.created * 1000);
  const facts = [
    time && made.toLocaleTimeString(language(), { hour: "2-digit", minute: "2-digit" }),
    date && made.toLocaleDateString(language(), { weekday: "short", day: "numeric", month: "short", year: "numeric" }),
    !p.code && t("not_filed"),
  ].filter(Boolean).join(" · ");
  const hits = p.parts.some(([, hit]) => hit);
  return h("a", { class: "entry", href: `#/page/${p.id}`, "data-id": String(p.id) },
    thumb(p),
    h("div", {}, h("strong", {}, p.about || opening.split("\n")[0].slice(0, 70) || (p.code ? pageLabel(p) : t("not_filed"))),
      facts && h("span", { class: "muted" }, facts),
      hits ? h("p", {}, p.parts.map(([text, hit]) => (hit ? h("mark", {}, text) : text))) : p.summary && h("p", { class: "sum" }, p.summary),
      p.todos.length > 0 && h("ul", { class: "todos" }, p.todos.slice(0, 4).map((x) => h("li", {}, x))),
      p.near && h("small", {}, t("near"))),
    p.code && (book ? bookTag(p) : (p.about || opening) && tag(pageLabel(p), p.check ? "unsure" : "")));
}

/** A calendar, dates and words on one side, and the pages that fit on the other. */
function finder(id) {
  const st = seekIn(id);
  const input = h("input", { type: "search", value: st.words, placeholder: t("search_box"), "aria-label": t("search_box"), autocomplete: "off", spellcheck: "false", enterkeyhint: "search" });
  const where = id ? null : h("select", {}, h("option", { value: "" }, t("all_notebooks")),
    state.notebooks.map((n) => h("option", { value: String(n.id), selected: String(n.id) === st.notebook }, `${n.code} ${n.title}`)));
  const from = h("input", { type: "date" });
  const to = h("input", { type: "date" });
  const todos = h("input", { type: "checkbox", checked: st.todos });
  const calendar = h("div", { class: "calendar" });
  let pages = [], redraw = () => {}, search = null;
  const list = follow(h("div", { class: "found" }), () => pages.map((p) => p.id), () => search);

  // How to show the pages: in which order, and as thumbnails or a list.
  const place = id ? "notebook" : "days";
  const order = () => (id ? liked("order", "date") : "date");
  const ascending = () => liked(`up-${order()}`, order() === "number" ? "1" : "0") === "1";
  const direction = h("button", { type: "button", onclick: () => { like(`up-${order()}`, ascending() ? "0" : "1"); drawDirection(); run(); } });
  const drawDirection = () => {
    const words = t(order() === "number" ? (ascending() ? "low_first" : "high_first") : ascending() ? "oldest_first" : "newest_first");
    direction.replaceChildren(icon(ascending() ? "up" : "down"), words);
  };
  drawDirection();
  const sorting = h("div", { class: "actions" },
    id > 0 && segments(t("order"), [["date", t("by_day")], ["number", t("by_page")]], order(), (value) => { like("order", value); drawDirection(); run(); }), direction);
  const folded = () => liked("dates", "1") === "0";
  const fold = h("button", { type: "button", class: "fold", onclick: () => { like("dates", folded() ? "1" : "0"); drawFold(); } });
  const drawFold = () => {
    fold.replaceChildren(icon("calendar"), t(folded() ? "show_dates" : "hide_dates"));
    fold.setAttribute("aria-expanded", String(!folded()));
    list.closest(".book")?.classList.toggle("no-dates", folded());
  };
  // How much time stands together. Going closer to one period doesn't change what the user likes.
  const step = () => st.step ?? liked("step", "day");
  const steps = h("div", { class: "steps" });
  const drawSteps = () => {
    steps.replaceChildren(segments(t("group_by"), STEPS.map((s) => [s, t(`step_${s}`)]), step(), (value) => {
      like("step", value);
      st.step = null;
      redraw();
    }));
  };
  drawSteps();
  const closer = (period) => {
    const { from: a, to: b } = wanted();
    const now = { from: a, to: b, step: st.step };
    pick(period.from, period.to, [...st.trail, now], STEPS[STEPS.indexOf(step()) + 1]);
    (wideScreen.matches ? list.closest(".book") : top)?.scrollIntoView();
  };
  const outAgain = () => {
    const before = st.trail.at(-1);
    pick(before.from, before.to, st.trail.slice(0, -1), before.step);
  };
  const layout = layoutChoice(place, () => redraw());
  const tools = h("div", { class: "tools" }, fold, sorting, steps, layout);
  // On a phone there is one line: how many pages, and two buttons for the rest.
  const status = h("div", { class: "status" });
  const names = new Map([[sorting, "order"], [steps, "group_by"], [layout, "layout"]]);
  const top = h("div", { class: "top" }, status, h("div", { class: "phone" },
    h("button", { type: "button", class: "round", "aria-label": t("find"), title: t("find"), "aria-expanded": "false", onclick: (e) => {
      controls.open = !controls.open;
      e.currentTarget.setAttribute("aria-expanded", String(controls.open));
      if (controls.open) controls.scrollIntoView({ block: "start" });
    } }, icon("search")),
    h("button", { type: "button", class: "round", "aria-label": t("view"), title: t("view"), onclick: () => borrow(t("view"), [...names.keys()], (el) => h("div", { class: "part" }, h("span", {}, t(names.get(el))), el)) }, icon("tune"))));

  // Tapping a page opens it, or chooses it while `chosen` is a set.
  let chosen = null;
  const bar = h("div", { class: "actions choosing", hidden: true });
  const choose = (next) => { chosen = next; drawChoice(); };
  const drawChoice = () => {
    for (const a of list.querySelectorAll("a[data-id]")) {
      if (chosen) a.setAttribute("aria-pressed", String(chosen.has(Number(a.dataset.id))));
      else a.removeAttribute("aria-pressed");
    }
    bar.hidden = !chosen;
    const all = chosen && pages.every((p) => chosen.has(p.id));
    bar.replaceChildren(...(chosen ? [
      h("button", { class: "primary", disabled: !chosen.size, onclick: act(() => readAgain({ pages: [...chosen] }, () => choose(null))) }, t("read_chosen", { n: chosen.size })),
      h("button", { onclick: () => choose(new Set(all ? [] : pages.map((p) => p.id))) }, t(all ? "choose_none" : "choose_all")),
      h("button", { disabled: !chosen.size, onclick: () => exportPages({ pages: [...chosen] }, chosen.size, notebook(id).code) }, t("export_n", { n: chosen.size })),
      h("button", { class: "quiet", onclick: () => choose(null) }, t("cancel")),
    ] : []));
  };
  list.addEventListener("click", (e) => {
    const a = chosen && !e.defaultPrevented && e.target.closest("a[data-id]");
    if (!a) return;
    e.preventDefault();
    const page = Number(a.dataset.id);
    if (!chosen.delete(page)) chosen.add(page);
    drawChoice();
  }, true);
  const inside = () => id || Number(where.value) || null;

  /** The days and the words to look for. A date that was typed counts more than the calendar. */
  const wanted = () => {
    const typed = readDates(input.value, new Date(), dayFirst);
    return typed ?? { from: st.from, to: st.to, rest: input.value.trim() };
  };
  const pick = (a, b, trail = [], step = trail.length ? st.step : null) => {
    // Now the calendar decides, so a typed date would only be in the way.
    const typed = readDates(input.value, new Date(), dayFirst);
    if (typed) input.value = typed.rest;
    if (!id) $("#nav input").value = input.value;
    [st.from, st.to] = a && b && a > b ? [b, a] : [a, b];
    st.month = null;
    Object.assign(st, { trail, step });
    drawSteps();
    run();
  };

  const today = iso(new Date());
  let marked = null; // The days with pages, for one month and notebook.
  const drawCalendar = ({ from: a, to: b }) => {
    const shown = st.month ?? (b || a || today).slice(0, 7);
    const [y, m] = shown.split("-").map(Number);
    const { from: first, to: last } = wholeMonth(y, m);
    const key = `${shown} ${inside()}`;
    if (marked?.key !== key) {
      const mine = marked = { key, days: new Set() };
      const query = new URLSearchParams({ from: seconds(first), to: seconds(plusDays(last, 1)), ...(inside() ? { notebook: inside() } : {}) });
      api("GET", `times?${query}`).then((times) => {
        if (marked !== mine) return;
        mine.days = new Set(times.map((s) => iso(new Date(s * 1000))));
        drawCalendar(wanted());
      }, () => {});
    }
    const turnTo = (step) => {
      st.month = iso(new Date(y, m - 1 + step, 1)).slice(0, 7);
      drawCalendar(wanted());
    };
    const focus = calendar.contains(document.activeElement) ? document.activeElement.dataset.focus : null;
    const monday = wholeWeek(today).from;
    const days = Array.from({ length: Number(last.slice(8)) }, (_, i) => plusDays(first, i));
    const end = b || (a ? today : "");
    calendar.replaceChildren(
      h("div", { class: "month" }, h("h2", {}, longDay(first, { month: "long", year: "numeric" })),
        h("button", { type: "button", class: "round", "data-focus": "back", "aria-label": t("month_before"), onclick: () => turnTo(-1) }, icon("back")),
        h("button", { type: "button", class: "round", "data-focus": "next", "aria-label": t("month_after"), disabled: shown >= today.slice(0, 7), onclick: () => turnTo(1) }, icon("next"))),
      h("div", { class: "days" },
        Array.from({ length: 7 }, (_, i) => h("span", { "aria-hidden": "true" }, longDay(plusDays(monday, i), { weekday: "narrow" }))),
        days.map((day, i) => {
          const on = Boolean(a || b) && day >= (a || "0") && day <= end;
          const has = marked.days.has(day);
          const cell = h("button", { type: "button", class: `${on ? "on" : ""} ${on && (day === a || day === end) ? "edge" : ""} ${has ? "has" : ""}`, "data-focus": day, disabled: day > today,
            "aria-pressed": String(on), "aria-label": `${longDay(day, { weekday: "long", day: "numeric", month: "long" })}${has ? `, ${t("has_pages")}` : ""}`,
            onclick: () => {
              if (a && a === b) return day === a ? pick("", "") : pick(a, day); // The second day makes a span.
              pick(day, day);
            } }, String(i + 1));
          if (i === 0) cell.style.gridColumnStart = String(((fromIso(day).getDay() + 6) % 7) + 1);
          return cell;
        })));
    if (focus) calendar.querySelector(`[data-focus="${focus}"]`)?.focus();
  };

  let asked = 0, timer;
  const run = act(async () => {
    const mine = ++asked;
    const want = wanted();
    Object.assign(st, { words: input.value, todos: todos.checked, notebook: where?.value ?? "" });
    lastWords = want.rest;
    from.value = want.from;
    to.value = want.to;
    drawCalendar(want);
    const found = await api("POST", "search", {
      order: order(), ascending: ascending(), query: want.rest, notebook: inside(), todos: todos.checked,
      from: want.from ? seconds(want.from) : null, to: want.to ? seconds(plusDays(want.to, 1)) : null,
    });
    if (mine !== asked) return; // A newer search is on its way.
    pages = found.pages;
    search = want.rest ? { words: want.rest, pages, total: found.total } : null;
    redraw = () => draw(want, found);
    redraw();
  });
  const draw = (want, { total, unread }) => {
    // Found pages come in the order in which they fit.
    sorting.hidden = Boolean(want.rest);
    steps.hidden = Boolean(want.rest) || order() === "number";
    const span = want.from || want.to ? spanOfDays(want.from, want.to) : "";
    status.replaceChildren(...[h("p", { role: "status" }, h("strong", {}, total ? countPages(total) : t("found_none")), span && ` · ${span}`),
      !steps.hidden && st.trail.length > 0 && h("button", { type: "button", class: "quiet", onclick: outAgain }, icon("back"), t("back")),
      (span || want.rest || todos.checked) && h("button", { type: "button", class: "quiet", onclick: () => { input.value = ""; todos.checked = false; pick("", ""); } }, t("show_all"))].filter(Boolean));
    const thumbs = liked(`layout-${place}`, "list") === "thumbs";
    const some = (group, how) => (thumbs
      ? h("div", { class: "tiles" }, group.map((p) => tile(p, id ? numberOf(p) : p.code ? pageLabel(p) : t("not_filed"), how.date && !steps.hidden && longDay(iso(new Date(p.created * 1000)), { day: "numeric", month: "short" }))))
      : h("div", { class: "entries" }, group.map((p) => peek.on(entry(p, { ...how, book: !id }), p))));
    const rows = [];
    if (want.rest || order() === "number") {
      rows.push(some(pages, { date: true }));
    } else {
      const size = step();
      const groups = [...Map.groupBy(pages, (p) => periodOf(iso(new Date(p.created * 1000)), size).from)];
      groups.forEach(([first, group], i) => {
        const whole = periodOf(first, size);
        // Only the part that is looked at: a week may reach into the next month.
        const period = { from: want.from > whole.from ? want.from : whole.from, to: want.to && want.to < whole.to ? want.to : whole.to };
        const [big, ...under] = nameOf(period, size, today);
        // The last one may go on beyond the pages that are shown.
        const count = (i < groups.length - 1 || total === pages.length) && h("small", {}, countPages(group.length));
        const name = [h("b", {}, big), under.map((words) => h("span", {}, words)), count];
        rows.push(h("section", { class: size === "day" ? "day" : "day long" },
          h("h3", {}, size === "day" ? name : h("button", { type: "button", class: "closer", title: t(`closer_${size}`), onclick: () => closer(period) }, h("span", {}, name), icon("next"))),
          some(group, size === "day" ? { time: true } : { date: true })));
      });
    }
    list.replaceChildren(...rows,
      ...(total > pages.length ? [h("p", { class: "muted" }, t(ascending() ? "oldest_only" : "newest_only", { n: pages.length }))] : []),
      ...(unread > 0 ? [h("p", { class: "muted" }, t("still_reading", { n: unread }))] : []));
    drawChoice();
  };

  input.addEventListener("input", () => { clearTimeout(timer); timer = setTimeout(() => { st.month = null; run(); }, 250); });
  for (const x of [where, todos]) x?.addEventListener("change", run);
  for (const x of [from, to]) x.addEventListener("change", () => pick(from.value, to.value));
  const quick = [["today", { from: today, to: today }], ["this_week", { from: wholeWeek(today).from, to: today }], ["this_month", { from: `${today.slice(0, 8)}01`, to: today }]];
  const more = h("details", { class: "seek" }, h("summary", {}, t("more_choices")), h("div", { class: "stack" },
    h("div", { class: "span" }, field(t("date_from"), from), field(t("date_to"), to)),
    where && field(t("search_in"), where), h("label", { class: "check" }, todos, t("with_todos"))));
  more.open = wideScreen.matches || st.todos || Boolean(st.notebook);
  const controls = h("details", { class: "seek" }, h("summary", {}, icon("search"), t("find_here")),
    h("form", { class: "stack", onsubmit: (e) => { e.preventDefault(); clearTimeout(timer); run(); input.blur(); } },
      h("label", { class: "words" }, icon("search"), input), calendar,
      h("div", { class: "actions quick" }, quick.map(([name, span]) => h("button", { type: "button", onclick: () => pick(span.from, span.to) }, t(name)))), more));
  // Folded away on a phone, where the pages matter more.
  controls.open = wideScreen.matches || Boolean(st.words || st.from || st.to || st.todos);
  return { controls, tools, top, bar, list, input, choose, start: () => { drawFold(); st.month = null; run(); } };
}
const wideScreen = matchMedia("(min-width: 860px)");
// The parts of a list have other places on a phone.
wideScreen.addEventListener("change", () => { if (state.open && ["notebook", "days", "search"].includes(address()[0])) show(); });

async function days() {
  await loadNotebooks();
  const find = finder(0);
  const view = book(null, [], [h("h1", {}, t("days")), wideScreen.matches && find.controls], [find.tools, find.top, !wideScreen.matches && find.controls, find.list], "all");
  view.addEventListener("shown", () => {
    const top = $("#nav input");
    top.value = find.input.value;
    screenWords = (words) => {
      find.input.value = words;
      find.input.dispatchEvent(new Event("input"));
    };
    find.input.addEventListener("input", () => { if (document.activeElement !== top) top.value = find.input.value; });
    find.start();
  });
  return view;
}

// ---------- the writing on a page ----------

/** The writing on a page: read by a model, corrected by the user. */
function writing(id, first, onLine) {
  const words = h("div", { class: "stack writing" });
  const topic = h("div", { class: "stack writing" });
  const box = h("div", { class: "stack writing" }, topic, words);
  const draw = (text) => {
    drawTopic(text);
    const box = words;
    const reading = text && ["queued", "running"].includes(text.state);
    if (!text || reading) {
      return box.replaceChildren(h("h2", {}, t("text")), h("p", { class: "muted" }, text?.error?.startsWith("ollama") ? problem(text.error) : t("text_reading")));
    }
    const area = h("textarea", { rows: String(Math.min(24, Math.max(5, text.text.split("\n").length + 1))), "aria-label": t("text"), spellcheck: "false" });
    area.value = text.text;
    const save = h("button", { class: "primary", disabled: true, onclick: act(async () => {
      await api("PUT", `versions/${id}/text`, { text: area.value });
      toast(t("saved"));
      draw({ ...text, state: "done", text: area.value.trim(), by_user: true, digest: text.digest_by_user ? text.digest : null });
      watch();
    }) }, t("save_text"));
    area.addEventListener("input", () => { save.disabled = false; });
    // Show the line with the cursor on the scan.
    const line = () => onLine(area.value.slice(0, area.selectionStart).split("\n").length - 1);
    for (const event of ["click", "keyup"]) area.addEventListener(event, line);
    box.replaceChildren(h("h2", {}, t("text")),
      h("p", { class: "muted" }, t(text.state === "failed" ? "text_failed" : text.by_user ? "text_yours" : text.text ? "text_check" : "text_none")),
      area, h("div", { class: "actions" }, save,
        ...(text.by_user ? [] : [h("button", { onclick: act(() => readAgain({ pages: [id] }, () => {
          draw({ ...text, state: "queued", error: null });
          watch();
        })) }, t("read_again"))])));
  };
  const drawTopic = (text) => topic.replaceChildren(...(text?.digest || text?.state === "done" && text.text ? [about(id, text, (digest) => drawTopic({ ...text, digest, digest_by_user: true }))] : []));
  const busy = (text) => !text || ["queued", "running"].includes(text.state) || Boolean(text.text && !text.digest);
  let last = first;
  let watching = false;
  const watch = async () => {
    if (watching) return;
    watching = true;
    while (true) {
      await new Promise((done) => setTimeout(done, 2000));
      if (!box.isConnected) break;
      const { text } = await api("GET", `versions/${id}`, null, { refresh: true }).catch(() => ({}));
      if (!box.isConnected) break;
      if (!text) continue;
      // Don't replace the box while someone may be typing in it.
      if (text.state !== last?.state || text.text !== last?.text) draw(text);
      else drawTopic(text);
      last = text;
      if (!busy(text)) break;
    }
    watching = false;
  };
  draw(first);
  return { box, start: () => { if (busy(first)) watch(); } };
}

const LISTS = ["keywords", "names", "dates", "todos"];

/** What the page is about: found by a model, or written by the user. */
function about(id, text, done) {
  const d = text.digest;
  if (!d) return h("p", { class: "muted" }, text.error?.startsWith("ollama") ? problem(text.error) : t("about_waiting"));
  const edit = () => {
    const input = { title: h("input", { value: d.title }), summary: h("textarea", { rows: "3" }) };
    input.summary.value = d.summary;
    for (const key of LISTS) {
      input[key] = h("textarea", { rows: String(Math.max(2, d[key].length)) });
      input[key].value = d[key].join("\n");
    }
    const box = dialog(t("about"), h("p", { class: "muted" }, t("about_help")), h("form", { class: "stack", onsubmit: act(async () => {
      const next = { title: input.title.value.trim(), summary: input.summary.value.trim() };
      for (const key of LISTS) next[key] = input[key].value.split("\n").map((x) => x.trim()).filter(Boolean);
      await api("PUT", `versions/${id}/digest`, next);
      box.close();
      toast(t("saved"));
      done(next);
    }) }, ["title", "summary", ...LISTS].map((key) => field(t(`d_${key}`), input[key])), h("button", { class: "primary" }, t("save"))));
  };
  const empty = !d.title && !d.summary && LISTS.every((key) => !d[key].length);
  return h("div", { class: "stack about" }, h("h2", {}, d.title || t("about")),
    empty ? h("p", { class: "muted" }, t("about_none")) : h("p", {}, d.summary),
    d.todos.length > 0 && h("ul", { class: "todos" }, d.todos.map((x) => h("li", {}, x))),
    h("dl", {}, LISTS.slice(0, 3).filter((key) => d[key].length).map((key) => [h("dt", {}, t(`d_${key}`)), h("dd", {}, d[key].join(", "))])),
    h("button", { class: "quiet", onclick: edit }, t("edit")));
}

// ---------- one page ----------

const KINDS = [["color", "clean"], ["contrast", "contrast"], ["vector", "vector"], ["original", "original"]];
let pictureKind = "color"; // Stays the same from page to page.

/** One page on the whole screen, to look at closely. */
function enlarge(ids, id) {
  const first = id;
  let kind = pictureKind, zoom, turn = 0, url;
  const stage = h("div", { class: "stage-large" });
  const percent = h("output", {});
  const where = h("span", { class: "where" });
  const free = () => { if (url) URL.revokeObjectURL(url); url = null; };
  const go = (step) => {
    const next = ids[ids.indexOf(id) + step];
    if (!next) return;
    id = next;
    draw();
  };
  const arrows = [-1, 1].map((step) => h("button", { class: `turn ${step < 0 ? "page_before" : "page_after"}`, "aria-label": t(step < 0 ? "page_before" : "page_after"), onclick: () => go(step) }, icon(step < 0 ? "back" : "next")));
  const draw = async () => {
    const mine = ++turn;
    zoom = null;
    percent.textContent = "";
    const at = ids.indexOf(id);
    where.textContent = ids.length > 1 ? t("place_of", { n: at + 1, all: ids.length }) : "";
    arrows.forEach((b, i) => { b.disabled = !ids[at + (i ? 1 : -1)]; });
    let src = imageUrl(id, kind);
    stage.replaceChildren(h("p", {}, t("export_wait")));
    try {
      if (kind === "vector") {
        const { blob } = await exportFile({ pages: [id] }, "svg");
        if (mine !== turn) return;
        free();
        src = url = URL.createObjectURL(blob);
      }
      const picture = h("img", { src, alt: "", draggable: "false" });
      await picture.decode();
      if (mine !== turn) return;
      // A fresh stage, so that nothing is left from the page before.
      const surface = h("div", { class: "surface" }, picture);
      stage.replaceChildren(surface);
      zoom = zoomable(surface, picture, { turned: go, changed: (scale) => { percent.textContent = `${Math.round(scale * 100)}%`; } });
      zoom.reset();
    } catch (e) {
      if (mine === turn) stage.replaceChildren(h("p", {}, e instanceof ApiError ? e.message : t("no_picture")));
    }
  };
  const box = h("dialog", { class: "viewer", "aria-label": t("enlarge"), onclose: () => {
    turn++;
    free();
    box.remove();
    // Unless the user is somewhere else by now.
    if (location.hash !== `#/page/${first}`) return;
    if (id !== first) location.replace(`#/page/${id}`);
    else if (kind !== pictureKind) main.querySelector(`[data-kind="${kind}"]`)?.click();
    pictureKind = kind;
  }, onkeydown: (e) => {
    const large = zoom?.scale > 1;
    const keys = {
      ArrowLeft: () => (large ? zoom.move(80, 0) : go(-1)), ArrowRight: () => (large ? zoom.move(-80, 0) : go(1)),
      ArrowUp: () => zoom?.move(0, 80), ArrowDown: () => zoom?.move(0, -80),
      "+": () => zoom?.by(1.4), "=": () => zoom?.by(1.4), "-": () => zoom?.by(1 / 1.4), 0: () => zoom?.reset(),
    };
    if (e.ctrlKey || e.metaKey || !keys[e.key]) return;
    e.preventDefault();
    keys[e.key]();
  } },
    h("header", {}, segments(t("picture"), KINDS.map(([value, label]) => [value, t(label)]), kind, (value) => { kind = value; draw(); }), where,
      h("div", { class: "zoom" }, h("button", { "aria-label": t("smaller"), title: t("smaller"), onclick: () => zoom?.by(1 / 1.4) }, icon("minus")), percent,
        h("button", { "aria-label": t("larger"), title: t("larger"), onclick: () => zoom?.by(1.4) }, icon("plus"))),
      h("button", { class: "shut", onclick: () => box.close() }, t("close"))),
    stage, arrows);
  document.body.append(box);
  box.showModal();
  draw();
}

/** Marks the words in a note without changing it. Returns the first place. */
function markWords(box, words) {
  if (!globalThis.CSS?.highlights) return null;
  CSS.highlights.delete("found");
  const wanted = [...new Set(words.toLowerCase().split(/\s+/).filter(Boolean))];
  const ranges = [];
  const texts = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
  while (texts.nextNode()) {
    const text = texts.currentNode.data.toLowerCase();
    if (text.length !== texts.currentNode.data.length) continue;
    for (const word of wanted) {
      for (let at = text.indexOf(word); at >= 0; at = text.indexOf(word, at + word.length)) {
        const range = new Range();
        range.setStart(texts.currentNode, at);
        range.setEnd(texts.currentNode, at + word.length);
        ranges.push(range);
      }
    }
  }
  if (ranges.length) CSS.highlights.set("found", new Highlight(...ranges));
  return ranges.reduce((first, r) => (!first || r.compareBoundaryPoints(Range.START_TO_START, first) < 0 ? r : first), null);
}

/** For a page that was opened from a search: all that was found, and the way to the next one. */
function results(view, n, at, go) {
  const { search, ids } = trail;
  // Beside the page, only the notebooks in which something was found.
  const codes = new Set(search.pages.map((p) => p.code));
  view.querySelector(".tabs")?.remove();
  view.append(bookTabs(state.notebooks.filter((b) => codes.has(b.code)), n));
  const open = liked("results", wideScreen.matches ? "open" : "closed") === "open";
  const step = (by, name) => h("button", { type: "button", disabled: !(at >= 0 && ids[at + by]), title: `${t(name)} (${by < 0 ? "←" : "→"})`, "aria-label": t(name), onclick: () => go(by) },
    by < 0 && icon("back"), h("span", {}, t(by < 0 ? "previous" : "next")), by > 0 && icon("next"));
  const list = h("ol", { class: "hits", hidden: !open, "aria-label": t("results") }, search.pages.map((p, i) => h("li", {},
    h("a", { href: `#/page/${p.id}`, "aria-current": i === at ? "true" : null, onclick: (e) => {
      if (e.ctrlKey || e.metaKey || e.shiftKey) return;
      e.preventDefault();
      if (!wideScreen.matches) like("results", "closed"); // On a phone the list lies over the page.
      if (i === at) return wideScreen.matches || toggle.click();
      location.replace(`#/page/${p.id}`);
    } }, h("b", {}, String(i + 1)),
    h("div", {}, h("strong", {}, p.about || openingOf(p).split("\n")[0].slice(0, 70) || (p.code ? pageLabel(p) : t("not_filed"))),
      p.parts.some(([, hit]) => hit) && h("p", {}, p.parts.map(([text, hit]) => (hit ? h("mark", {}, text) : text)))),
    p.code && bookTag(p)))),
    search.total > search.pages.length && h("li", { class: "muted" }, t("best_only", { n: search.pages.length, all: search.total })));
  const here = () => {
    const now = list.querySelector("[aria-current]");
    if (now) list.scrollTop = now.offsetTop - (list.clientHeight - now.offsetHeight) / 2;
  };
  const toggle = h("button", { type: "button", "aria-expanded": String(open), "aria-label": t("results"), title: t("results"), onclick: () => {
    list.hidden = !list.hidden;
    toggle.setAttribute("aria-expanded", String(!list.hidden));
    like("results", list.hidden ? "closed" : "open");
    here();
  } }, icon("list"), h("span", {}, t("results")));
  const bar = h("nav", { class: "result-bar", "aria-label": t("results") }, toggle,
    h("p", {}, h("q", {}, search.words), " ", h("span", {}, t("result_of", { n: at + 1, all: ids.length }))),
    h("div", { class: "steps" }, step(-1, "result_before"), step(1, "result_after")));
  view.querySelector(".leaves").before(bar);
  if (wideScreen.matches) view.querySelector(".leaf.right").prepend(list);
  else bar.append(list);
  view.addEventListener("shown", here);
}

async function pageView(id) {
  const [p] = await Promise.all([api("GET", `versions/${id}`), loadNotebooks()]);
  const n = p.state === "filed" ? notebook(p.notebook) : null;
  // The pages around this one: those of the list it was opened from, or of its notebook.
  if (!trail?.ids.includes(id)) {
    trail = p.trashed ? { ids: [id], from: "#/trash" } : n ? { ids: (await api("GET", `notebooks/${n.id}`)).pages.map((o) => o.version), from: `#/notebook/${n.id}` }
      : { ids: (await api("GET", "review")).map((o) => o.id), from: "#/review" };
  }
  const { ids, from } = trail;
  drawNav();
  if (p.typed) return noteView(p, n, ids, from);
  const at = ids.indexOf(ids.includes(id) ? id : p.versions[0]?.id);
  const go = (step) => {
    const next = at >= 0 && ids[at + step];
    // Not a step in the browser's history, so "back" leads to the list.
    if (next) location.replace(`#/page/${next}`);
  };
  const picture = h("div", { class: "picture" });
  const tabs = h("div", { class: "segments", role: "group" });
  const marks = h("div", { class: "marks" });
  const mark = (areas) => marks.replaceChildren(...areas.map(([left, top, right, bottom]) => {
    const box = h("i");
    Object.assign(box.style, { left: `${left * 100}%`, top: `${top * 100}%`, width: `${(right - left) * 100}%`, height: `${(bottom - top) * 100}%` });
    return box;
  }));
  let places = null;
  const showLine = act(async (n) => {
    places ??= api("GET", `versions/${id}/areas`);
    const area = (await places)[n];
    mark(area ? [area] : []);
  });
  let shown;
  const look = (kind) => {
    shown = pictureKind = kind;
    marks.hidden = false;
    for (const b of tabs.children) b.setAttribute("aria-pressed", String(b.dataset.kind === kind));
    const ready = p.ready || kind === "original";
    if (kind === "vector") {
      picture.replaceChildren(h("p", { class: "muted" }, t("export_wait")));
      exportFile({ pages: [id] }, "svg").then(({ blob }) => {
        const url = URL.createObjectURL(blob);
        if (shown === kind) picture.replaceChildren(h("img", { src: url, alt: "", onload: () => URL.revokeObjectURL(url) }), marks);
      }, (e) => { if (shown === kind) picture.replaceChildren(h("p", { class: "muted" }, e.message)); });
      return;
    }
    marks.hidden = kind === "original";
    picture.replaceChildren(ready ? h("img", { src: `${imageUrl(id, kind)}?${Date.now()}`, alt: "" }) : h("p", { class: "muted" }, t("reprocessing")), marks);
  };
  const kinds = KINDS.filter(([kind]) => (p.ready || kind !== "vector") && (!p.ink || kind === "color" || kind === "vector"));
  tabs.append(...kinds.map(([kind, label]) => h("button", { "data-kind": kind, onclick: () => look(kind) }, t(label))));
  look(kinds.some(([kind]) => kind === pictureKind) ? pictureKind : "color");
  picture.addEventListener("click", () => enlarge(ids.includes(id) ? ids : [id], id));
  const arrow = (step, name) => h("button", { class: `turn ${name}`, "aria-label": t(name), title: t(name), disabled: !(at >= 0 && ids[at + step]), onclick: () => go(step) }, icon(step < 0 ? "back" : "next"));
  const back = notebook(Number(/^#\/notebook\/(\d+)/.exec(from)?.[1]));
  const searched = trail.search && at >= 0;
  const pager = h("div", { class: "pager" }, h("a", { href: from }, icon("back"), searched ? t("back_to_results") : back ? back.title || back.code : t({ "#/review": "sort", "#/days": "days", "#/capture": "recent", "#/trash": "trash" }[from] ?? "notebooks")),
    !searched && at >= 0 && ids.length > 1 && h("span", { class: "muted" }, t("place_of", { n: at + 1, all: ids.length })), !p.trashed && p.state !== "review" && p.state !== "unsorted" && moreButton());

  const text = writing(id, p.text, showLine);
  const filed = p.state === "filed";
  const date = new Date(p.created * 1000).toLocaleString(language());
  const asks = p.state === "review" || p.state === "unsorted" || filed && p.check;
  /** After an answer, go on with the next page that waits. */
  const answered = async () => {
    await tick();
    if (from !== "#/review") return show();
    trail = { from, ids: ids.filter((other) => other !== id) };
    const next = trail.ids[Math.min(at, trail.ids.length - 1)];
    location.replace(next ? `#/page/${next}` : from);
  };
  /** After deleting, back to the list where the page was. This page isn't there any more, also not for "back". */
  const deleted = async () => {
    trail = null;
    location.replace(n ? `#/notebook/${n.id}` : "#/review");
    await tick();
  };
  const actions = p.trashed ? h("div", { class: "actions" }, h("button", { class: "primary", onclick: act(async () => {
    await api("POST", `versions/${id}/restore`);
    toast(t("put_back_done"));
    trail = null;
    await tick();
    show();
  }) }, t("put_back"))) : h("div", { class: `actions ${asks && !filed ? "" : "for-menu"}` },
    !asks && h("button", { class: filed ? "" : "primary", onclick: () => chooseNotebook(id, p.number ?? p.question?.number, async () => { await tick(); show(); }) }, t(filed ? "move" : "choose_notebook")),
    p.ink && !n && h("button", { class: "primary", onclick: () => { location.hash = `#/redraw/${id}`; } }, icon("pen"), t("draw_more")),
    !p.ink && h("button", { onclick: act(async () => {
      const { found } = await api("POST", `versions/${id}/edges`);
      if (!found) return toast(t("whole_unclear"));
      await tick();
      show();
    }) }, t("find_edges")),
    !p.ink && h("button", { onclick: () => adjust(p) }, t("adjust")),
    // A sheet taken as an open book is cut in half, and the other way round.
    !p.ink && h("button", { onclick: act(async () => { await api("POST", `versions/${id}/book`, p.side === "single"); await tick(); show(); }) }, t(p.side === "single" ? "is_book" : "is_page")),
    p.suffix && !p.ink && h("button", { onclick: act(async () => { await api("POST", `versions/${id}/file`, { notebook: p.notebook, number: p.number, new_version: true }); await tick(); show(); }) }, t("same_page", { n: p.number })),
    !n && p.ready && h("button", { onclick: () => exportPages({ pages: [id] }, 1, "page") }, t("export")),
    filed && h("button", { class: "quiet", onclick: act(async () => { await api("POST", `versions/${id}/unsort`); toast(t("undone")); await tick(); show(); }) }, t("undo")),
    (filed || !asks) && deleteButton(`versions/${id}`, deleted, p.ink ? "delete_drawing" : undefined));
  const view = book(p.trashed ? null : n, [
    n && p.ink && h("button", { onclick: () => { location.hash = `#/redraw/${id}`; } }, icon("pen"), t("draw_more")),
    n && p.ready && h("button", { onclick: () => exportPages({ pages: [id] }, 1, pageLabel(p)) }, t("export"))],
    [pager, tabs, h("div", { class: "turning" }, picture, arrow(-1, "page_before"), arrow(1, "page_after"))],
    h("div", { class: "stack" },
      h("div", { class: "about-page" }, filed ? bookTag(p) : !asks && h("h1", {}, t(p.trashed ? "in_trash" : p.state === "pending" ? "processing" : p.state === "review" ? "review" : p.state === "discarded" ? "hidden_duplicate" : "q_unsorted")),
        h("p", { class: "muted" }, t(p.ink ? "drawn_on" : "photographed", { date }), p.trashed && wasAt(p) && ` · ${wasAt(p)}`)),
      incomplete(p) && h("div", { class: "notice stack" }, h("p", {}, t(`whole_${p.whole}`)), h("div", { class: "actions" },
        h("a", { class: "button", href: "#/capture" }, t("retake")),
        h("button", { onclick: act(async () => { await api("POST", `versions/${id}/whole`); show(); }) }, t("whole_fine")))),
      asks && h("div", { class: "asking" }, ask(p, answered, deleted)),
      !filed && actions,
      text.box,
      !asks && p.reasons?.length > 0 && [h("h2", {}, t(filed ? "why" : "why_waiting")), reasons(p)],
      filed && actions,
      p.versions.length > 1 && [h("h2", {}, t("versions")), h("ul", { class: "reasons" }, p.versions.map((v, i) =>
        h("li", {}, h("a", { href: `#/page/${v.id}`, "aria-current": v.id === id ? "true" : null }, new Date(v.created * 1000).toLocaleString(language())), i === 0 && ` (${t("current")})`)))]), "page");
  swipes(view, go);
  if (searched) results(view, n, at, go);
  view.addEventListener("shown", () => {
    turnPages = go;
    text.start();
    if (lastWords && p.ready) api("POST", `versions/${id}/spots`, { query: lastWords }).then(mark, () => {});
    if (p.ready) return;
    refresh = async () => { if ((await api("GET", `versions/${id}`, null, { refresh: true })).ready) show(); };
  });
  return view;
}

// ---------- typed notes ----------

/** The app locks itself when nothing is heard from the user for a while. Writing and drawing count. */
let told = 0;
function alive() {
  if (Date.now() - told < 60_000) return;
  told = Date.now();
  api("GET", "state").catch(() => {});
}

const namesIn = (text) => [...text.matchAll(/!\[[^\]]*\]\(([^)\s]+)\)/g)].map((m) => m[1]);
const base64 = (blob) => new Promise((done, failed) => {
  const reader = new FileReader();
  reader.onload = () => done(reader.result.slice(reader.result.indexOf(",") + 1));
  reader.onerror = () => failed(reader.error);
  reader.readAsDataURL(blob);
});

/** The parts of a note as elements. `fresh` has the pictures that are not stored yet. */
function noteParts(id, title, text, fresh = new Map()) {
  const names = new Map();
  const content = [title && h("h1", {}, title), markdown(h, text, (name) => {
    const src = fresh.get(name)?.url ?? (id && /^[^/:~]+$/.test(name) ? `/api/versions/${id}/files/${encodeURIComponent(name)}` : null);
    if (src) names.set(src, name);
    return src;
  })];
  return { content, nameOf: (image) => names.get(image.getAttribute("src")) ?? "" };
}

/** Title, tags and text of a note, with pictures, and a drawing on top. `save` gets them, and the screen changes after it. */
function noteForm(first, save, cancel) {
  const fresh = new Map(); // Pictures by their names in the text.
  let strokes = first.ink?.strokes ?? [];
  let base = null; // The note as it was when these strokes were drawn.
  const title = h("input", { value: first.title, placeholder: t("d_title"), "aria-label": t("d_title"), maxlength: "200", autocomplete: "off" });
  const tags = h("input", { value: first.tags.join(", "), placeholder: t("note_tags"), "aria-label": t("note_tags"), autocomplete: "off" });
  const text = h("textarea", { rows: "14", "aria-label": t("text"), placeholder: t("note_hint") });
  text.value = first.text;
  const strip = h("div", { class: "strip" });
  const preview = h("div", { class: "preview" });
  const changed = () => { unsaved = location.hash; alive(); };

  /** Lay the note out as it is now, with its drawing. */
  async function arrange(note = { title: title.value, text: text.value }) {
    const parts = noteParts(first.id, note.title.trim(), note.text, fresh);
    const place = notePaper(h, parts.content, parts.nameOf);
    preview.replaceChildren(place.el);
    const layout = await place.measure();
    base ??= layout;
    const moved = moveInk(strokes, base, layout);
    place.set(moved);
    return { place, layout, moved };
  }
  let timer;
  const shown = () => strokes.length > 0 || namesIn(text.value).length > 0;
  const look = () => {
    clearTimeout(timer);
    preview.classList.toggle("off", !shown());
    if (shown()) arrange().catch(console.error);
    strip.replaceChildren(...[...new Set(namesIn(text.value))].map((name) => {
      const src = fresh.get(name)?.url ?? (first.id && !/[/:~]/.test(name) ? `/api/versions/${first.id}/files/${encodeURIComponent(name)}` : null);
      return src && h("figure", {}, h("img", { src, alt: name }), h("button", { type: "button", class: "round", "aria-label": t("remove"), title: t("remove"), onclick: () => {
        text.value = text.value.replace(/!\[[^\]]*\]\(([^)\s]+)\)\n{0,2}/g, (all, other) => (other === name ? "" : all));
        changed();
        look();
      } }, icon("close")));
    }).filter(Boolean));
  };

  async function attach(files) {
    for (const file of files) {
      const bitmap = await createImageBitmap(file).catch(() => null);
      if (!bitmap) { toast(t("e_bad_picture")); continue; }
      bitmap.close();
      const end = { "image/png": "png", "image/webp": "webp", "image/gif": "gif" }[file.type] ?? "jpg";
      const stem = file.name.replace(/\.[^.]*$/, "").replace(/[^\p{L}\p{N}_-]+/gu, "-").slice(0, 40).replace(/^-+|-+$/g, "") || "picture";
      const name = `${stem}-${Date.now().toString(36)}${fresh.size}.${end}`;
      fresh.set(name, { blob: file, url: URL.createObjectURL(file) });
      const [before, after] = [text.value.slice(0, text.selectionStart), text.value.slice(text.selectionEnd)];
      const gap = (part) => (!part || part.endsWith("\n\n") ? "" : part.endsWith("\n") ? "\n" : "\n\n");
      const start = `${before}${gap(before)}![](${name})\n\n`;
      text.value = start + after.replace(/^\n+/, "");
      text.setSelectionRange(start.length, start.length);
      changed();
    }
    look();
  }
  const pictures = (list) => [...(list ?? [])].filter((f) => f.type.startsWith("image/"));
  const picker = h("input", { type: "file", accept: "image/jpeg,image/png,image/webp,image/gif", multiple: true, hidden: true, onchange: act(async () => {
    const files = [...picker.files];
    picker.value = "";
    await attach(files);
  }) });
  for (const [event, from] of [["paste", "clipboardData"], ["drop", "dataTransfer"]]) text.addEventListener(event, (e) => {
    const files = pictures(e[from]?.files);
    if (!files.length) return;
    e.preventDefault();
    attach(files).catch(console.error);
  });

  /** Draw on the note as it is now. Tells whether something was drawn. */
  const draw = async () => {
    if (!title.value.trim() && !text.value.trim()) throw new ApiError("empty_note");
    preview.classList.remove("off");
    const { place, layout, moved } = await arrange();
    return new Promise((done) => {
      main.append(drawOn({ h, t, icon, onDraw: changed }, place, layout, moved, (next, different) => {
        if (different) [strokes, base] = [next, layout];
        look();
        done(different);
      }, () => { look(); done(false); }, title.value.trim() || t("typed_note")));
    });
  };

  const store = async () => {
    const note = { title: title.value, tags: tags.value.split(/[,，、]/).map((x) => x.trim().replace(/^#/, "")).filter(Boolean), text: text.value, pictures: [], ink: null };
    if (strokes.length) {
      preview.classList.remove("off");
      // As the server stores it, so that it looks the same afterwards.
      const { layout, moved } = await arrange({ title: note.title, text: note.text.replace(/^\n+/, "").trimEnd() });
      note.ink = inkOf(moved, layout);
    } else if (first.ink) note.ink = { width: 520, height: 735, paper: "plain", strokes: [] };
    for (const name of new Set(namesIn(note.text))) if (fresh.has(name)) note.pictures.push({ name, data: await base64(fresh.get(name).blob) });
    await save(note);
    for (const { url } of fresh.values()) URL.revokeObjectURL(url);
  };
  const form = h("form", { class: "stack write", oninput: () => {
    changed();
    clearTimeout(timer);
    timer = setTimeout(look, 700);
  }, onsubmit: act(store) }, title, tags,
    h("div", { class: "actions" }, h("button", { type: "button", onclick: () => picker.click() }, icon("picture"), t("add_pictures")),
      h("button", { type: "button", onclick: act(draw) }, icon("pen"), t("draw_on"))), picker,
    text, strip, h("p", { class: "muted" }, t("note_help")),
    h("div", { class: "actions" }, h("button", { class: "primary" }, t("save")), h("button", { type: "button", class: "quiet", onclick: () => { if (!unsaved || confirm(t("leave_unsaved"))) { unsaved = null; cancel(); } } }, t("cancel"))),
    preview);
  return { form, focus: () => { look(); (first.text ? text : title).focus(); }, draw, store };
}

async function writeNote(id) {
  await loadNotebooks();
  const n = notebook(id);
  if (!n) throw new ApiError("not_found");
  const { form, focus } = noteForm({ title: "", tags: [], text: "" }, async (note) => {
    const made = await api("POST", "typed", { notebook: id, ...note });
    unsaved = null;
    trail = null;
    toast(t("saved"));
    location.replace(`#/page/${made.id}`);
  }, () => { location.hash = `#/notebook/${id}`; });
  const view = book(n, [], [h("div", { class: "pager" }, h("a", { href: `#/notebook/${id}` }, icon("back"), n.title || n.code)), form], h("div", { class: "stack" }, h("h2", {}, t("write_note")), h("p", {}, t("write_note_help")),
    h("p", { class: "muted" }, t("write_or_draw"), " ", h("a", { href: `#/draw/${id}` }, t("draw_sheet")))), "page typing");
  view.addEventListener("shown", focus);
  return view;
}

/** A blank sheet for drawing by hand, or one that was drawn before (`version`). */
async function drawSheet(id, version) {
  const [ink] = await Promise.all([version ? api("GET", `versions/${version}/ink`) : null, loadNotebooks()]);
  const n = notebook(id);
  if (version ? !ink : !n) throw new ApiError("not_found");
  const save = (then) => act(async () => {
    const now = board.value();
    if (!now.strokes.length) throw new ApiError("empty_drawing");
    const drawing = { width: ink?.width ?? 1000, height: ink?.height ?? 1414, ...now };
    const made = version && !board.changed() ? {} : await api(version ? "PUT" : "POST", version ? `drawings/${version}` : "drawings", { notebook: id, ink: drawing });
    unsaved = null;
    trail = null;
    board.end();
    toast(t("saved"));
    then(version ?? made.id);
  });
  const board = pad({
    h, t, icon, title: n ? n.title || n.code : t("draw_sheet"), choosePaper: true, width: ink?.width ?? 1000, height: ink?.height ?? 1414, strokes: ink?.strokes,
    paper: ink?.paper ?? (PAPERS.includes(localStorage.getItem("paper")) ? localStorage.getItem("paper") : "ruled"),
    onDraw: () => { unsaved = location.hash; alive(); },
    onClose: () => { unsaved = null; location.replace(version ? `#/page/${version}` : `#/notebook/${id}`); },
    buttons: [!version && h("button", { type: "button", class: "wide-only", onclick: save(show) }, t("pad_next")),
      !version && h("button", { type: "button", class: "round phone", "aria-label": t("pad_next"), title: t("pad_next"), onclick: save(show) }, icon("plus")),
      h("button", { type: "button", class: "primary", onclick: save((made) => location.replace(`#/page/${made}`)) }, t("save"))],
  });
  return h("section", {}, board.el);
}

async function noteView(p, n, ids, from) {
  const { id } = p;
  const ink = p.ink ? await api("GET", `versions/${id}/ink`) : null;
  const d = p.text.digest ?? { title: "", keywords: [], todos: [] };
  const at = ids.indexOf(ids.includes(id) ? id : p.versions[0]?.id);
  const go = (step) => { if (at >= 0 && ids[at + step]) location.replace(`#/page/${ids[at + step]}`); };
  const again = async () => { await tick(); show(); };
  const place = h("div", { class: "stack" });
  const parts = noteParts(id, d.title, p.text.text);
  const inky = ink && notePaper(h, parts.content, parts.nameOf);
  inky?.set(ink.strokes);
  const paper = inky?.el ?? h("article", { class: "paper" }, parts.content);
  const read = () => place.replaceChildren(paper);
  const edit = async (drawing) => {
    const { form, focus, draw, store } = noteForm({ id, title: d.title, tags: d.keywords, text: p.text.text, ink }, async (note) => {
      await api("PUT", `typed/${id}`, note);
      unsaved = null;
      toast(t("saved"));
      show();
    }, read);
    place.replaceChildren(form);
    if (drawing !== true) return focus();
    // Straight to the pen, and back when it is done. Not saved, the form keeps what was drawn.
    if (await draw()) await store();
    else { unsaved = null; read(); }
  };
  read();
  const step = (by, name) => h("button", { class: "round", "aria-label": t(name), title: t(name), disabled: !(at >= 0 && ids[at + by]), onclick: () => go(by) }, icon(by < 0 ? "back" : "next"));
  const back = notebook(Number(/^#\/notebook\/(\d+)/.exec(from)?.[1]));
  const actions = p.trashed ? h("div", { class: "actions" }, h("button", { class: "primary", onclick: act(async () => { await api("POST", `versions/${id}/restore`); toast(t("put_back_done")); trail = null; await again(); }) }, t("put_back")))
    : h("div", { class: "actions" }, h("button", { class: "primary", onclick: act(edit) }, t("edit")), h("button", { onclick: act(() => edit(true)) }, icon("pen"), t("draw_on")),
      h("button", { onclick: () => chooseNotebook(id, null, again) }, t(n ? "move" : "choose_notebook")),
      h("button", { onclick: () => exportPages({ pages: [id] }, 1, n ? pageLabel(p) : "note") }, t("export")),
      deleteButton(`versions/${id}`, async () => { trail = null; location.replace(n ? `#/notebook/${n.id}` : "#/review"); await tick(); }, "delete_note"));
  const searched = trail.search && at >= 0;
  const imported = p.reasons?.map((r) => ({ imported: "md", imported_keep: "json" })[r.key]).find(Boolean);
  const view = book(p.trashed ? null : n, [], [
    h("div", { class: "pager" }, h("a", { href: from }, icon("back"), searched ? t("back_to_results") : back ? back.title || back.code : t({ "#/review": "sort", "#/days": "days", "#/trash": "trash" }[from] ?? "notebooks")),
      !searched && at >= 0 && ids.length > 1 && [h("span", { class: "muted" }, t("place_of", { n: at + 1, all: ids.length })), step(-1, "page_before"), step(1, "page_after")]), place],
    h("div", { class: "stack" },
      h("div", { class: "about-page" }, n ? bookTag(p) : h("h1", {}, t(p.trashed ? "in_trash" : "q_unsorted")),
        h("p", { class: "muted" }, t("written_on", { date: new Date(p.created * 1000).toLocaleString(language()) }), p.trashed && wasAt(p) && ` · ${wasAt(p)}`)),
      d.keywords.length > 0 && h("p", { class: "tags" }, d.keywords.map((k) => h("span", {}, `#${k}`))),
      d.todos.length > 0 && [h("h2", {}, t("d_todos")), h("ul", { class: "todos" }, d.todos.map((x) => h("li", {}, x)))],
      actions,
      imported && h("p", {}, h("a", { href: imageUrl(id, "original"), download: `${d.title.replace(/[\\/:*?"<>|]/g, "-") || "note"}.${imported}` }, t("original_file"))),
      p.versions.length > 1 && [h("h2", {}, t("versions")), h("ul", { class: "reasons" }, p.versions.map((v, i) =>
        h("li", {}, h("a", { href: `#/page/${v.id}`, "aria-current": v.id === id ? "true" : null }, new Date(v.created * 1000).toLocaleString(language())), i === 0 && ` (${t("current")})`)))]), "page typing");
  if (searched) results(view, n, at, go);
  view.addEventListener("shown", () => {
    turnPages = go;
    // Also the words with a similar spelling, which the search has marked.
    const similar = searched && trail.search.pages[at].parts.filter(([, hit]) => hit).map(([words]) => words);
    const first = searched && markWords(paper, [trail.search.words, ...similar].join(" "));
    // In a long note, the first of the words may be far below.
    if (first) requestAnimationFrame(() => {
      const { bottom } = first.getBoundingClientRect();
      if (bottom > innerHeight - 90) window.scrollBy(0, bottom - innerHeight / 2);
    });
  });
  return view;
}

// ---------- import ----------

/** Notes from other programs: first a look at what is there, then the import. */
async function importNotes() {
  const [{ found, target }] = await Promise.all([api("GET", "notes"), loadNotebooks()]);
  const wanted = Number(address()[1]);
  const folder = h("input", { value: target.folder || found[0] || "", spellcheck: "false", autocomplete: "off", placeholder: t("obsidian_example"), "aria-label": t("import_folder") });
  const file = h("input", { type: "file", accept: ".zip,.md,.markdown,application/zip,text/markdown", multiple: true, hidden: true });
  const result = h("div", { class: "stack", role: "status" });
  let source = null; // Asks the server about the chosen folder or files.

  const list = (key, names, how = "notice") => names.length > 0 && h("details", { class: how }, h("summary", {}, t(key, { n: names.length })), h("ul", { class: "reasons" }, names.slice(0, 200).map((x) => h("li", {}, x))));
  const line = (key, n, how = "muted") => n > 0 && h("p", { class: how }, t(key, { n }));
  const ask = async (to) => {
    result.replaceChildren(h("p", { class: "muted" }, t(to.notebook ? "import_wait" : "import_looking")));
    try {
      return await source(to);
    } catch (e) {
      result.replaceChildren();
      throw e;
    }
  };
  const look = async (next) => {
    source = next;
    const r = await ask({ notebook: null, update: false, archived: true });
    const into = h("select", {}, h("option", { value: "" }, t("import_new_book")), active().map((n) => h("option", { value: String(n.id), selected: n.id === wanted }, `${n.code} ${n.title}`)));
    const name = h("input", { value: t("import_book_name"), maxlength: "200" });
    const naming = field(t("import_named"), name);
    const drawNaming = () => { naming.hidden = Boolean(into.value); };
    into.addEventListener("change", drawNaming);
    drawNaming();
    const update = h("input", { type: "checkbox", checked: true });
    const archived = h("input", { type: "checkbox", checked: true });
    const start = act(async () => {
      let id = Number(into.value);
      if (!id && r.new > (archived.checked ? 0 : r.archived)) id = (await api("POST", "notebooks", { title: name.value })).id;
      // Changed notes go to the pages they have already.
      done(await ask({ notebook: id || active()[0].id, update: r.changed > 0 && update.checked, archived: archived.checked }), id);
    });
    result.replaceChildren(...[
      h("h2", {}, r.new || r.changed ? t("import_found", { n: r.new }) : t("import_nothing")),
      r.titles.length > 0 && h("p", { class: "muted" }, r.titles.join(" · "), r.new > r.titles.length && " …"),
      line("import_pictures", r.pictures), line("import_same", r.same), line("import_ours", r.ours), line("import_empty", r.empty), line("import_trashed", r.trashed), line("import_others", r.others),
      list("import_without", r.without), list("import_kept", r.kept), list("import_failed", r.failed),
      r.changed > 0 && h("label", { class: "check" }, update, h("span", {}, t("import_changed", { n: r.changed }))),
      r.archived > 0 && h("label", { class: "check" }, archived, h("span", {}, t("import_archived", { n: r.archived }))),
      r.new > 0 && [field(t("import_into"), into, t("import_into_help")), naming],
      (r.new > 0 || r.changed > 0) && h("button", { class: "primary", onclick: start }, t("import_start")),
    ].flat().filter(Boolean));
  };
  const done = (r, id) => {
    result.replaceChildren(...[
      h("h2", {}, t("import_done")), line("import_stored", r.stored, "good"), line("import_updated", r.updated, "good"),
      list("import_without", r.without), list("import_kept", r.kept), list("import_failed", r.failed),
      id > 0 && r.stored > 0 && h("a", { class: "button primary", href: `#/notebook/${id}` }, t("import_open")),
    ].filter(Boolean));
    loadNotebooks().catch(() => {});
  };

  file.addEventListener("change", act(async () => {
    const files = [...file.files];
    file.value = "";
    if (!files.length) return;
    const zips = files.filter((f) => /\.zip$/i.test(f.name));
    if (zips.length > 1 || (zips.length && files.length > 1)) return toast(t("import_one_zip"));
    if (zips.length) return look((to) => api("POST", `import/zip?update=${to.update}&archived=${to.archived}${to.notebook ? `&notebook=${to.notebook}` : ""}`, zips[0]));
    const notes = await Promise.all(files.map(async (f) => [f.name, await f.text()]));
    await look((to) => api("POST", "import/texts", { notes, ...to }));
  }));
  const others = found.filter((path) => path !== folder.value);
  return h("section", {}, h("div", { class: "pager" }, h("a", { href: wanted ? `#/notebook/${wanted}` : "#/settings" }, icon("back"), wanted ? notebook(wanted)?.title || t("notebooks") : t("settings"))),
    h("h1", {}, t("import")), h("p", {}, t("import_help")),
    h("form", { class: "stack", onsubmit: act(() => look((to) => api("POST", "import/folder", { folder: folder.value, ...to }))) },
      field(t("import_folder"), folder, t("import_folder_help")),
      others.map((path) => h("button", { type: "button", class: "quiet", onclick: () => { folder.value = path; } }, path)),
      h("div", { class: "actions" }, h("button", {}, t("import_look")), h("button", { type: "button", onclick: () => file.click() }, t("import_files")), file)),
    result,
    h("details", { class: "stack" }, h("summary", {}, t("import_how")), h("ul", { class: "reasons" }, t("import_from").map((x) => h("li", {}, x)))));
}

/** Maps places from 0 to 1 onto four corners, as a camera sees them. */
function onto([a, b, c, d]) {
  const sx = a[0] - b[0] + c[0] - d[0], sy = a[1] - b[1] + c[1] - d[1];
  const x1 = b[0] - c[0], y1 = b[1] - c[1], x2 = d[0] - c[0], y2 = d[1] - c[1];
  const all = x1 * y2 - x2 * y1;
  const g = (sx * y2 - x2 * sy) / all, k = (x1 * sy - sx * y1) / all;
  return ([u, v]) => [0, 1].map((i) => ((b[i] - a[i] + g * b[i]) * u + (d[i] - a[i] + k * d[i]) * v + a[i]) / (g * u + k * v + 1));
}

/** Drag four corners on the original photo. Their order also holds the rotation. */
function adjust(p) {
  let quad = p.quad.map((c) => [...c]);
  const NS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", "0 0 1 1");
  svg.setAttribute("preserveAspectRatio", "none");
  const shape = document.createElementNS(NS, "polygon");
  svg.append(shape);
  // The estimated shape of a curved page. It moves with the corners.
  const curve = document.createElementNS(NS, "polygon");
  curve.setAttribute("class", "curve");
  if (p.curve) svg.append(curve);
  let turned = 0;
  const area = h("div", { class: "adjust" }, h("img", { src: imageUrl(p.id, "original"), alt: "" }), svg);
  const draw = () => {
    shape.setAttribute("points", quad.map((c) => c.join(",")).join(" "));
    if (p.curve) {
      const place = onto([...quad.slice(turned), ...quad.slice(0, turned)]);
      curve.setAttribute("points", p.curve.map((c) => place(c).join(",")).join(" "));
    }
    knobs.forEach((k, i) => {
      k.style.left = `${quad[i][0] * 100}%`;
      k.style.top = `${quad[i][1] * 100}%`;
      k.textContent = i === 0 ? "↖" : "";
    });
  };
  const move = (i, x, y) => {
    quad[i] = [x, y].map((v) => Math.min(1, Math.max(0, v)));
    draw();
  };
  const knobs = quad.map((_, i) => h("button", {
    type: "button", "aria-label": `${t("adjust")} ${i + 1}`,
    onpointerdown: (e) => e.currentTarget.setPointerCapture(e.pointerId),
    onpointermove: (e) => {
      if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
      const r = area.getBoundingClientRect();
      move(i, (e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height);
    },
    onkeydown: (e) => {
      const step = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
      if (!step) return;
      e.preventDefault();
      move(i, quad[i][0] + step[0] * 0.004, quad[i][1] + step[1] * 0.004);
    },
  }));
  area.append(...knobs);
  draw();
  const box = dialog(t("adjust"), h("p", {}, t(p.curve ? "adjust_curve" : "adjust_help")), h("div", { class: "center" }, area),
    h("div", { class: "actions" },
      // Naming the next corner "top left" turns the page a quarter to the right.
      h("button", { onclick: () => { quad = [quad[3], ...quad.slice(0, 3)]; turned = (turned + 1) % 4; draw(); } }, t("rotate")),
      h("button", { class: "primary", onclick: act(async () => { await api("POST", `versions/${p.id}/corners`, quad); box.close(); show(); }) }, t("apply"))));
}

// ---------- backup ----------

const megabytes = (bytes) => (bytes < 1e9 ? `${Math.max(1, Math.round(bytes / 1e6))} MB` : `${(bytes / 1e9).toFixed(1)} GB`);

function backups() {
  const box = h("div", { class: "stack" });
  const draw = async () => {
    const { now, folder, files } = await api("GET", "backups", null, { refresh: true });
    box.replaceChildren(h("h2", {}, t("backup")), h("p", {}, t("backup_help")),
      now.failed ? h("p", { class: "bad" }, t("backup_failed")) : now.finished ? h("p", { class: "good" }, t("backup_done")) : "",
      now.running
        ? h("p", { class: "notice", role: "status" }, t("backup_running", { n: now.total ? Math.floor((now.done / now.total) * 100) : 0 }))
        : h("button", { onclick: act(async () => { await api("POST", "backups"); await draw(); }) }, t("backup_start")),
      h("small", {}, t("backup_folder", { folder })),
      h("ul", { class: "files" }, files.slice(0, 5).map((f) => h("li", {}, h("a", { href: `/api/backups/${encodeURIComponent(f.name)}`, download: f.name }, f.name), ` ${megabytes(f.size)}`))));
    if (now.running) setTimeout(() => { if (box.isConnected) draw().catch(() => {}); }, 700);
  };
  draw().catch(() => {});
  return box;
}

/** Closing the app in the browser, on the computer where it runs. */
function closeApp() {
  if (!["127.0.0.1", "localhost", "[::1]"].includes(location.hostname)) return null;
  const quit = act(async () => {
    if (!confirm(t("quit_sure"))) return;
    state.quit = state.run;
    await api("POST", "quit");
    // The drive is only free once the program has ended.
    for (let i = 0; i < 40 && state.online; i++) {
      await new Promise((r) => setTimeout(r, 300));
      state.misses = 2;
      await loadState({ refresh: true });
    }
    if (state.online) return toast(t("quit_slow"));
    await show();
  });
  return h("div", { class: "stack" }, h("h2", {}, t("quit")), h("p", {}, t("quit_help")), h("button", { onclick: quit }, t("quit")));
}

/** On a new installation: continue with the notes of an old one. */
function restoreBackup() {
  const wait = h("p", { class: "muted", role: "status" });
  const file = h("input", { type: "file", accept: ".zip,application/zip", hidden: true, onchange: act(async () => {
    if (!file.files[0]) return;
    wait.textContent = t("restore_wait");
    try {
      await api("POST", "restore", file.files[0]);
      await loadState();
      await show();
      toast(t("restore_done"));
    } finally {
      wait.textContent = "";
      file.value = "";
    }
  }) });
  return h("div", { class: "stack" }, h("button", { class: "quiet", onclick: () => file.click() }, t("restore")), file, wait);
}

// ---------- settings ----------

// ---------- trash ----------

const wasAt = (p) => {
  const n = p.was && notebook(p.was.notebook);
  return n ? t("was_at", { code: pageLabel({ code: n.code, ...p.was }) }) : "";
};

function emptyTrash(count, done) {
  return h("button", { class: "bad", disabled: !count, onclick: () => {
    const box = dialog(t("trash_now"), h("p", {}, t(count === 1 ? "trash_sure_1" : "trash_sure_n", { n: count })), h("p", { class: "muted" }, t("trash_kept")), h("div", { class: "actions" },
      h("button", { class: "primary", onclick: act(async () => {
        await api("DELETE", "trash");
        box.close();
        toast(t("trash_done"));
        done();
      }) }, t("delete_yes")), h("button", { onclick: () => box.close() }, t("delete_no"))));
  } }, t("trash_now"));
}

function trashSettings(s) {
  const days = [...new Set([1, 7, 30, 90, 0, s.trash_days])].sort((a, b) => (a || Infinity) - (b || Infinity));
  const choice = h("select", { onchange: act(async () => { await api("POST", "trash", Number(choice.value)); toast(t("saved")); }) },
    days.map((n) => h("option", { value: String(n), selected: n === s.trash_days }, n ? t(n === 1 ? "trash_day_1" : "trash_day_n", { n }) : t("trash_never"))));
  return h("div", { class: "stack" }, h("h2", {}, t("trash")), h("p", {}, t("trash_help")),
    field(t("trash_after"), choice, t("trash_after_help")),
    h("div", { class: "actions" }, h("a", { class: "button", href: "#/trash" }, `${t("trash_open")} (${s.trash})`), emptyTrash(s.trash, show)));
}

async function trash() {
  const [{ pages, photos, days }] = await Promise.all([api("GET", "trash"), loadNotebooks()]);
  const back = h("div", { class: "pager" }, h("a", { href: "#/settings" }, icon("back"), t("settings")));
  if (!pages.length && !photos.length) return h("section", {}, back, h("h1", {}, t("trash")), h("div", { class: "empty" }, h("h2", {}, t("trash_empty")), h("p", {}, t("trash_empty_sub"))));
  const left = (x) => {
    if (!days) return "";
    const n = Math.max(0, Math.ceil((x.trashed + days * 86400 - Date.now() / 1000) / 86400));
    return t(n === 0 ? "left_0" : n === 1 ? "left_1" : "left_n", { n });
  };
  const putBack = (path) => h("button", { onclick: act(async () => { await api("POST", `${path}/restore`); toast(t("put_back_done")); await tick(); show(); }) }, t("put_back"));
  return h("section", { "data-wide": "1" }, back, h("div", { class: "head" }, h("h1", {}, t("trash")), emptyTrash(pages.length + photos.length, show)),
    follow(h("div", { class: "tiles thrown" },
      pages.map((p) => h("div", {}, tile({ ...p, check: false }, wasAt(p) || t("q_unsorted"), left(p)), putBack(`versions/${p.id}`))),
      photos.map((c) => h("div", {}, h("div", { class: "tile" }, h("i", { class: "blank" }), h("span", {}, t("no_page_found"), h("small", {}, left(c)))), putBack(`captures/${c.id}`)))), () => pages.map((p) => p.id)));
}

async function settings() {
  const [s] = await Promise.all([api("GET", "settings"), loadNotebooks()]);
  const pick = (name) => h("select", { name }, [...new Set([s[name], ...s.models])].map((m) => h("option", { value: m, selected: m === s[name] }, m)));
  const remote = !/^https?:\/\/(localhost|127\.|\[::1\])/.test(s.ollama_url);
  const saveOllama = act(async (event) => {
    await api("POST", "settings", Object.fromEntries(new FormData(event.target)));
    toast(t("saved"));
    show();
  });
  const savePassword = act(async (event) => {
    const form = new FormData(event.target);
    if (form.get("new") !== form.get("again")) return toast(t("passwords_differ"));
    await api("POST", "password", { password: form.get("old"), new: form.get("new") });
    event.target.reset();
    toast(t("password_changed"));
  });
  const saveSecond = act(async (event) => {
    const form = new FormData(event.target);
    if (form.get("second") !== form.get("second_again")) return toast(t("seconds_differ"));
    await api("POST", "second", { password: form.get("old"), second: form.get("second") });
    await loadState();
    toast(t("second_saved"));
    show();
  });
  const choose = h("select", { onchange: (e) => { setLanguage(e.target.value); show(); } },
    [["en", "English"], ["zh-Hant", "繁體中文"]].map(([value, name]) => h("option", { value, selected: value === language() }, name)));
  return h("section", { class: "settings" }, h("h1", {}, t("settings")),
    field(t("language"), choose),
    h("div", { class: "field" }, h("span", {}, t("theme")),
      segments(t("theme"), [["auto", t("theme_auto")], ["light", t("theme_light")], ["dark", t("theme_dark")]], liked("theme", "auto"), (value) => { like("theme", value); theme(); })),
    h("form", { class: "stack", onsubmit: saveOllama }, h("h2", {}, t("ollama")), h("p", {}, t("ollama_help")),
      h("p", { class: s.reachable ? "good" : "bad" }, t(s.reachable ? "reachable" : "unreachable")),
      remote && h("p", { class: "notice" }, t("remote_warning")),
      field(t("address"), h("input", { name: "ollama_url", value: s.ollama_url, required: true, spellcheck: "false" })),
      field(t("model"), pick("code_model")),
      field(t("text_model"), pick("text_model"), t("text_model_help")),
      h("h2", {}, t("comfy")), h("p", {}, t("comfy_help")),
      h("p", { class: s.painter ? "good" : "muted" }, s.painter ? t("comfy_with", { name: s.painter }) : t(`e_${s.painter_problem}`)),
      field(t("address"), h("input", { name: "comfy_url", value: s.comfy_url, required: true, spellcheck: "false" })),
      h("button", {}, t("save"))),
    h("div", { class: "stack" }, h("h2", {}, t("read_all")), h("p", {}, t("read_all_help")), readingNow(),
      h("button", { onclick: act(() => readAgain({})) }, t("read_all"))),
    trashSettings(s),
    h("div", { class: "stack" }, h("h2", {}, t("import")), h("p", {}, t("import_help")), h("a", { class: "button", href: "#/import" }, t("import_open_screen"))),
    obsidianSettings(),
    backups(),
    closeApp(),
    h("form", { class: "stack", onsubmit: savePassword }, h("h2", {}, t("security")), h("p", {}, t("lock_help")),
      h("button", { type: "button", onclick: act(async () => { await api("POST", "lock"); state.open = false; show(); }) }, t("lock_now")),
      field(t("old_password"), secret("old", "current-password")), field(t("password_new"), secret("new", "new-password"), lengthHelp()),
      field(t("password_again"), secret("again", "new-password")), h("button", {}, t("change_password"))),
    h("form", { class: "stack", onsubmit: saveSecond }, h("h2", {}, t("second")),
      h("p", { class: state.recovery === "second" ? null : "notice" }, t({ second: "second_set", key: "second_missing", none: "second_none" }[state.recovery])),
      field(t("old_password"), secret("old", "current-password")), ...newSecond(),
      h("button", {}, t(state.recovery === "second" ? "change_second" : "set_second"))),
    h("div", { class: "stack print" }, h("h2", {}, t("how_codes")), tag("A01-12", "huge"), h("ol", {}, t("rules").map((r) => h("li", {}, r))),
      h("button", { onclick: () => print() }, t("print"))));
}

// ---------- start ----------

/** Regular update of the queue, the badge and the current screen. */
async function tick() {
  const before = `${state.open} ${state.online} ${state.ready}`;
  await loadState({ refresh: true });
  if (before !== `${state.open} ${state.online} ${state.ready}`) await show();
  else drawNav();
  drawReading();
  refresh?.();
}

document.addEventListener("keydown", (e) => {
  const step = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
  if (!step || !turnPages || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey || document.querySelector("dialog[open]") || e.target.closest("input, textarea, select")) return;
  turnPages(step);
});
window.addEventListener("hashchange", () => {
  if (unsaved && location.hash === unsaved) return;
  if (unsaved && !confirm(t("leave_unsaved"))) {
    location.hash = unsaved;
    return;
  }
  show();
});
window.addEventListener("beforeunload", (e) => { if (unsaved || held) e.preventDefault(); });
window.addEventListener("online", tick);
document.addEventListener("visibilitychange", () => { if (!document.hidden) tick(); });
setInterval(() => { if (!document.hidden) tick(); }, 3000);
navigator.serviceWorker?.register("/sw.js");

theme();
await loadState();
await show();
if (state.open) sendStored().catch(console.error);
