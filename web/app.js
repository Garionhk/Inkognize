import * as camera from "/camera.js";
import { fromIso, iso, plusDays, readDates, wholeMonth, wholeWeek } from "/dates.js";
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
    answer = await fetch(`/api/${path}`, { method, headers, body: raw ? body : body && JSON.stringify(body) });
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
  search: ["M4.5 11a6.5 6.5 0 1 0 13 0a6.5 6.5 0 1 0-13 0", "m16 16 4.5 4.5"],
  camera: ["M3.5 7.5h4l1.6-2.5h5.8l1.6 2.5h4v11.5h-17z", "M8.4 13a3.6 3.6 0 1 0 7.2 0a3.6 3.6 0 1 0-7.2 0"],
  settings: ["M4 7h9M18 7h2M4 17h2M11 17h9", "M13.1 7a2.4 2.4 0 1 0 4.8 0a2.4 2.4 0 1 0-4.8 0", "M6.1 17a2.4 2.4 0 1 0 4.8 0a2.4 2.4 0 1 0-4.8 0"],
  back: ["m15 5-7 7 7 7"], next: ["m9 5 7 7-7 7"], plus: ["M12 5v14M5 12h14"], minus: ["M5 12h14"],
  list: ["M9 6h11M9 12h11M9 18h11", "M4 6h.01M4 12h.01M4 18h.01"], thumbs: ["M4 4h6.5v7H4zM13.5 4H20v7h-6.5zM4 14h6.5v6H4zM13.5 14H20v6h-6.5z"],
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
function follow(box, ids) {
  box.addEventListener("click", (e) => {
    if (!e.defaultPrevented && e.target.closest('a[href^="#/page/"]')) trail = { ids: ids(), from: location.hash || "#/notebooks" };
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
    const opening = (p.parts ?? []).map(([text]) => text).join("").trim();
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

/** A page as a small picture. */
const tile = (p, words) => peek.on(h("a", { class: "tile", href: `#/page/${p.id}`, "data-id": String(p.id), draggable: "false" },
  p.ready ? h("img", { src: imageUrl(p.id, "thumb"), alt: "", loading: "lazy", draggable: "false" }) : h("i", { class: "blank" }),
  h("span", { class: p.check ? "bad" : "" }, words, p.versions > 1 && ` ×${p.versions}`)), p);

// ---------- state and navigation ----------

const state = { reading: 0, reading_seconds: 0, again: 0, ready: true, normal: true, recovery: "none", open: false, online: true, review: 0, notebooks: [], next: null };
let batch = null; // Notebook being captured, or null.
let spread = localStorage.getItem("spread") === "1";
let refresh = null; // Updates the current screen, if it can.
let turnPages = null; // Goes to the next page (1) or the one before (-1), on the screen with one page.
let trail = null; // The list a page was opened from: its pages in order, and its address.
let screenWords = null; // Takes the words from the search box at the top, on the screen with the days.

async function loadState(options) {
  try {
    const fresh = await api("GET", "state", null, options);
    Object.assign(state, { problem: null, next_try: null, waiting: 0, failed: 0, reading: 0, reading_seconds: 0, again: 0 }, fresh, { online: true });
  } catch {
    state.online = false;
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

const screens = { notebooks: shelf, days, review, settings, capture, search: days };
/** Where a screen without its own place in the navigation belongs. */
const PLACE = { "": "notebooks", notebook: "notebooks", page: "notebooks", search: "days" };
const address = () => location.hash.slice(2).split("/");

/** Built once, then only updated: the search box must keep its focus and its words. */
function drawNav() {
  const nav = $("#nav");
  const [name, id] = address();
  // A page belongs to the list it was opened from.
  const list = name === "page" && trail?.ids.includes(Number(id)) ? trail.from.split("/")[1] : name;
  const here = PLACE[list] ?? list;
  nav.hidden = !state.open && state.online;
  if (nav.dataset.language !== language()) {
    nav.dataset.language = language();
    const words = h("input", { type: "search", placeholder: t("search_box"), "aria-label": t("search_box"), autocomplete: "off", spellcheck: "false", enterkeyhint: "search",
      oninput: () => screenWords?.(words.value) });
    nav.replaceChildren(
      h("a", { class: "brand", href: "#/notebooks" }, "墨識 Inkognize"),
      ...["notebooks", "days", "review"].map((place) => h("a", { href: `#/${place}`, "data-place": place }, t(place === "review" ? "sort" : place), place === "review" && h("b", { hidden: true }))),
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
  const mine = ++turn;
  camera.stop();
  refresh = null;
  screenWords = null;
  turnPages = null;
  peek.hide();
  const words = $("#nav input");
  if (words && document.activeElement !== words) words.value = "";
  document.querySelectorAll("dialog").forEach((d) => d.close());
  drawNav();
  document.body.classList.toggle("closed", !state.open && state.online);
  const [name, id] = address();
  let view;
  try {
    if (!state.online) view = await capture();
    else if (!state.ready) view = setup();
    else if (!state.open) view = unlock();
    else if (name === "notebook") view = await notebookPages(Number(id));
    else if (name === "page") view = await pageView(Number(id));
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

function gate(title, intro, ...rest) {
  const strip = () => h("img", { class: "strip-art", src: "/art/garden-wide.webp", alt: "" });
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
  await loadState();
  await loadNotebooks();
  await show();
  sendWaiting();
}

// ---------- photos waiting on this device ----------

const PHOTOS = "image/jpeg,image/png,image/webp,image/heic,image/heif,.heic,.heif";
/** Trying again would not help with these. */
const REFUSED = ["unsupported_photo", "bad_request", "pdf_locked", "pdf_long", "too_big"];

const outbox = {
  db: new Promise((done, fail) => {
    const open = indexedDB.open("inkognize", 1);
    open.onupgradeneeded = () => open.result.createObjectStore("photos", { keyPath: "id" });
    open.onsuccess = () => done(open.result);
    open.onerror = () => fail(open.error);
  }),
  async run(mode, work) {
    const store = (await this.db).transaction("photos", mode, { durability: "strict" }).objectStore("photos");
    const request = work(store);
    return new Promise((done, fail) => {
      store.transaction.oncomplete = () => done(request.result);
      store.transaction.onabort = store.transaction.onerror = () => fail(store.transaction.error);
    });
  },
  all() { return this.run("readonly", (s) => s.getAll()).then((list) => list.sort((a, b) => a.time - b.time)); },
  put(photo) { return this.run("readwrite", (s) => s.put(photo)); },
  remove(id) { return this.run("readwrite", (s) => s.delete(id)); },
};

function randomId() {
  return [...crypto.getRandomValues(new Uint8Array(16))].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** Keep the photo on this device first, then send. Capturing never waits. */
async function keep(blob) {
  await outbox.put({ id: randomId(), time: Date.now() + Math.random(), blob, spread, batch: batch?.id ?? null });
  refresh?.();
  sendWaiting();
}

let sending = false;
async function sendWaiting() {
  if (sending || !state.open) return;
  sending = true;
  try {
    for (;;) {
      const photo = (await outbox.all()).find((p) => !p.error);
      if (!photo) break;
      const query = new URLSearchParams({ client_id: photo.id, spread: String(photo.spread), taken: String(Math.floor(photo.time / 1000)) });
      if (photo.batch) query.set("batch", photo.batch);
      try {
        const { pages } = await api("POST", `captures?${query}`, photo.blob);
        if (pages > 1) toast(t("pdf_pages", { n: pages }));
        await outbox.remove(photo.id);
      } catch (e) {
        // Refused photos stay visible until the user removes them. Others wait.
        if (!REFUSED.includes(e.key)) break;
        await outbox.put({ ...photo, error: e.key });
      }
      refresh?.();
    }
  } finally {
    sending = false;
  }
}

// ---------- capture ----------

async function capture() {
  if (state.open && state.online) await loadNotebooks({ refresh: true }).catch(() => {});
  const video = h("video", { playsinline: "", muted: true, autoplay: true });
  const outline = h("canvas", { class: "outline" });
  const hint = h("p", { class: "hint", role: "status" });
  const stage = h("div", { class: "stage off" }, video, outline, hint);
  const shutter = h("button", { class: "shutter", "aria-label": t("snap"), disabled: true });
  const files = h("input", { type: "file", accept: `${PHOTOS},application/pdf,.pdf`, multiple: true, hidden: true });
  files.addEventListener("change", act(async () => {
    for (const file of files.files) await keep(file);
    files.value = "";
  }));

  const mode = h("div", { class: "segments", role: "group" }, [false, true].map((value) =>
    h("button", { "aria-pressed": String(spread === value), onclick: (e) => {
      spread = value;
      localStorage.setItem("spread", value ? "1" : "0");
      for (const b of e.currentTarget.parentNode.children) b.setAttribute("aria-pressed", String(b === e.currentTarget));
    } }, t(value ? "spread" : "single"))));

  const chip = h("button", { class: "chip" });
  const drawChip = () => chip.replaceChildren(...(batch ? [tag(batch.code), batch.title] : [t("any_notebook")]));
  chip.onclick = () => {
    const box = dialog(t("batch_title"), h("p", {}, t("batch_help")),
      h("button", { class: "row", onclick: () => { batch = null; drawChip(); box.close(); } }, t("any_notebook")),
      covers(active(), (n) => { batch = n; drawChip(); box.close(); }));
  };
  drawChip();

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

  const watch = () => {
    if (!video.isConnected || !video.srcObject) return;
    if (video.videoWidth && !document.hidden) {
      const seen = camera.inspect(video);
      hint.textContent = t(seen.warning ?? "steady");
      hint.classList.toggle("warn", Boolean(seen.warning));
      stage.style.setProperty("--ratio", `${video.videoWidth} / ${video.videoHeight}`);
      outline.width = video.clientWidth;
      outline.height = video.clientHeight;
      if (seen.outline) {
        const pen = outline.getContext("2d");
        pen.beginPath();
        seen.outline.forEach(([x, y]) => pen.lineTo(x * outline.width, y * outline.height));
        pen.closePath();
        pen.lineWidth = 3;
        pen.strokeStyle = seen.warning ? "#ffb454" : "#7fe0b0";
        pen.stroke();
      }
    }
    setTimeout(watch, 220);
  };

  shutter.onclick = act(async () => {
    const blob = await camera.take(video);
    stage.classList.remove("flash");
    void stage.offsetWidth; // Restart the animation.
    stage.classList.add("flash");
    navigator.vibrate?.(20);
    await keep(blob);
  });

  const notice = h("div");
  let sentPages = [];
  const list = follow(h("div", { class: "strip" }), () => sentPages);
  const view = h("section", { class: "capture", "data-wide": "1" },
    h("div", { class: "finder" }, h("div", { class: "bar" }, mode, chip), stage,
      h("div", { class: "bar controls" }, h("button", { onclick: () => files.click() }, t("upload")), shutter, h("span")), files),
    h("div", { class: "side" }, notice, h("h2", {}, t("recent")), list));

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

  let urls = [];
  const update = async () => {
    const waiting = await outbox.all();
    let recent = [];
    if (state.open && state.online) recent = await api("GET", "recent", null, { refresh: true }).then((list) => { warn(list); return list; }).catch(() => []);
    urls.forEach((u) => URL.revokeObjectURL(u));
    urls = [];
    const notes = [];
    if (!state.online) notes.push(t("offline"));
    else if (!state.open && waiting.length) notes.push(t("locked_pending"));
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
        h("span", { class: p.error ? "bad" : "" }, p.error ? t(`e_${p.error}`) : t("on_phone")),
        p.error && h("button", { class: "quiet", onclick: async () => { await outbox.remove(p.id); update(); } }, t("remove")));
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

/** Ask, then delete a photo that is in no notebook. */
function deleteButton(path, done) {
  return h("button", { class: "quiet bad", onclick: () => {
    const box = dialog(t("delete_photo"), h("p", {}, t("delete_sure")), h("div", { class: "actions" },
      h("button", { class: "primary", onclick: act(async () => {
        await api("DELETE", path);
        box.close();
        toast(t("deleted"));
        await done();
      }) }, t("delete_yes")),
      h("button", { onclick: () => box.close() }, t("delete_no"))));
  } }, t("delete_photo"));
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
];
/** The colors for the user's own picture, until others are chosen. */
const OWN = { name: "own", title: "#211d1d", banner: "#fbf7ea", band: "#211d1d", tab: "#5a4636" };
const TITLES = [["#8c2f1d", "red"], ["#8a5a12", "ochre"], ["#1f4a32", "green"], ["#16365c", "blue"], ["#4b3f86", "violet"], ["#211d1d", "black"], ["#ffffff", "white"]];
const BANNERS = [["#fbf7ea", "ivory"], ["#fbe9d6", "peach"], ["#e3ecd9", "pale_green"], ["#dfe8f1", "pale_blue"], ["#ece4f5", "pale_violet"], ["#1d3560", "blue"], ["#8c2f1d", "red"], ["#211d1d", "black"]];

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
  const base = own ? OWN : ART.find((a) => a.name === art) ?? ART[((n.code.charCodeAt(0) - 65) * 99 + Number(n.code.slice(1)) - 1) % ART.length];
  const ownPicture = own && (n.picture ?? `/api/notebooks/${n.id}/cover?${n.cover}`);
  const look = { ...base, title: title ?? base.title, banner: banner ?? base.banner, face: ownPicture || `/art/${base.name}.webp`, wide: ownPicture || `/art/${base.name}-wide.webp` };
  // White words must be readable on the tab.
  if (title || banner) look.tab = [look.title, look.banner].find((c) => contrast(c, "#ffffff") >= 4.5) ?? base.tab;
  return look;
}
const colors = ({ title, banner, band, tab }) => ({ title, banner, band, tab });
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
function book(n, chips, left, right, extra = "") {
  const art = n && artOf(n);
  const picture = () => h("img", { class: "banner-art", src: art.wide, alt: "" });
  const frame = h("div", { class: "frame" },
    n && h("header", { class: "banner" }, picture(), h("h1", { class: "plate" }, h("a", { href: `#/notebook/${n.id}` }, n.title || n.code))),
    n && chips.some(Boolean) && h("div", { class: "chips" }, chips),
    h("div", { class: "leaves" }, h("div", { class: "leaf left" }, left), h("div", { class: "leaf right" }, right)),
    n && h("div", { class: "banner low", "aria-hidden": "true" }, picture()));
  if (n) look(frame, colors(art));
  const tabs = n && active().length > 1 && h("nav", { class: "tabs", "aria-label": t("notebooks") }, active().slice(0, 10).map((other) =>
    look(h("a", { href: `#/notebook/${other.id}`, "aria-current": other.id === n.id ? "true" : null }, h("span", {}, other.title || other.code)), colors(artOf(other)))));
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

function taken(id, existing, notebookId, number, done) {
  const other = numberInput(null);
  other.required = true;
  return h("div", { class: "stack" },
    h("div", { class: "pair" },
      h("figure", {}, h("img", { src: imageUrl(existing, "color"), alt: "" }), h("figcaption", {}, t("already_there"))),
      h("figure", {}, h("img", { src: imageUrl(id, "color"), alt: "" }), h("figcaption", {}, t("new_photo")))),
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
  const view = h("section", {}, h("div", { class: "head" }, h("h1", {}, t("review")), layoutChoice("review", () => draw())), box);
  const draw = () => {
    const thumbs = liked("layout-review", "list") === "thumbs";
    if (thumbs) view.dataset.wide = "1";
    else delete view.dataset.wide;
    main.className = thumbs ? "wide" : "";
    box.replaceChildren(...(thumbs ? [h("div", { class: "tiles" }, list.map((p) => tile({ ...p, check: false }, whatToDo(p))))] : list.map(question)));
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

function question(p) {
  const card = h("article", { class: "question" });
  const done = async () => {
    card.remove();
    await tick();
    if (!main.querySelector(".question")) show();
  };
  const body = ask(p, done);
  if (p.question?.kind !== "taken" || p.state === "filed") card.append(h("a", { class: "photo", href: `#/page/${p.id}` }, p.ready && h("img", { src: imageUrl(p.id, "color"), alt: "", loading: "lazy" })));
  card.append(body);
  return card;
}

/** Ask where a page belongs. */
function ask(p, done) {
  const q = p.question ?? {};
  const candidates = (q.candidates ?? []).map(notebook).filter(Boolean);
  const other = h("button", { onclick: () => chooseNotebook(p.id, q.number ?? p.number, done) }, t("other_notebook"));
  const later = h("button", { class: "quiet", onclick: act(async () => { await api("POST", `versions/${p.id}/unsort`); done(); }) }, t("later"));
  const remove = p.state === "filed" ? null : deleteButton(`versions/${p.id}`, done);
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
function notebookForm({ id, code, title = "", style, cover: file, pages = 0 }) {
  const n = { id, code: code ?? state.next, title, pages, cover: file, picture: null, style: { art: null, title: null, banner: null, ...style } };
  let mine = null; // A picture that was just chosen
  let sent = null;
  const save = act(async (event) => {
    const form = new FormData(event.target);
    // Kept across attempts, so a failed photo doesn't register a second notebook.
    id ??= (await api("POST", "notebooks", { title: n.title, code: code ?? null })).id;
    if (mine && n.style.art === "own" && sent !== mine) {
      await api("PUT", `notebooks/${id}/cover?cut=${cut.checked}`, mine);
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
    for (const b of pictures.querySelectorAll("button[data-art]")) b.setAttribute("aria-pressed", String(b.dataset.art === art.name));
    own.hidden = !n.cover;
    own.firstChild.src = n.cover ? n.picture ?? `/api/notebooks/${id}/cover?${n.cover}` : "";
    cutting.hidden = !mine || art.name !== "own";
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
  const own = pictureButton("own", "");
  const upload = h("input", { type: "file", accept: PHOTOS, hidden: true, onchange: () => {
    if (!upload.files[0]) return;
    mine = upload.files[0];
    if (n.picture) URL.revokeObjectURL(n.picture);
    n.picture = URL.createObjectURL(mine);
    n.cover = "new";
    choose("own");
  } });
  const cut = h("input", { type: "checkbox" });
  const cutting = h("label", { class: "check" }, cut, h("span", {}, t("cut_cover")));
  const pictures = h("div", { class: "pictures", role: "group", "aria-label": t("cover_picture") }, own, ART.map((a) => pictureButton(a.name, `/art/${a.name}.webp`)));

  const box = dialog(id ? t("design_cover") : t("add_notebook"), h("form", { class: "design", onsubmit: save }, shown,
    h("div", { class: "stack" },
      !id && h("div", { class: "newcode" }, h("p", {}, t("next_code")), tag(n.code, "huge")),
      field(t("title_on_banner"), h("input", { value: title, maxlength: "120", placeholder: t("title_hint"), autocomplete: "off", oninput: (e) => { n.title = e.target.value.trim(); draw(); } })),
      h("div", { class: "part" }, h("span", {}, t("cover_picture")), pictures, h("button", { type: "button", onclick: () => upload.click() }, icon("plus"), t("my_picture")), upload, cutting),
      h("div", { class: "part" }, h("span", {}, t("title_color")), titles),
      h("div", { class: "part" }, h("span", {}, t("banner_color")), banners), poor,
      field(t("inside_photo"), h("input", { type: "file", name: "inside", accept: PHOTOS }), t("inside_help")),
      h("button", { class: "primary" }, t("save")))));
  box.classList.add("designer");
  box.addEventListener("close", () => n.picture && URL.revokeObjectURL(n.picture));
  draw();
}

async function notebookPages(id) {
  const [{ pages, missing }] = await Promise.all([api("GET", `notebooks/${id}`), loadNotebooks()]);
  const n = notebook(id);
  const ranges = missing.map(([a, b]) => (a === b ? a : `${a}–${b}`)).join(", ");
  const find = finder(id);
  const chips = [
    h("button", { onclick: () => notebookForm(n) }, t("design_cover")),
    pages.length > 0 && h("button", { onclick: () => find.choose(new Set()) }, t("choose_pages")),
    pages.length > 0 && h("button", { onclick: () => exportPages({ notebook: id }, pages.length, `${n.code} ${n.title}`.trim()) }, t("export")),
  ];
  const notes = h("div", { class: "stack notes" },
    h("p", { class: "note" }, tag(n.code), " ", countPages(pages.length), ranges && `. ${t("missing", { list: ranges })}`),
    !n.paper && h("p", { class: "notice" }, t("paper_missing")), readingNow(),
    h("div", { class: "actions" },
      pages.length > 0 && h("button", { class: "quiet", onclick: act(() => readAgain({ notebook: id })) }, t("read_notebook")),
      h("button", { class: "quiet", onclick: act(async () => { await api("PATCH", `notebooks/${id}`, { archived: !n.archived }); show(); }) }, t(n.archived ? "unarchive" : "archive"))));
  const view = pages.length
    ? book(n, chips, [find.controls, notes], [find.tools, find.bar, find.list])
    : book(n, chips, notes, h("div", { class: "empty" }, h("h2", {}, t("notebook_empty")), !n.archived && h("button", { class: "primary", onclick: () => { batch = n; location.hash = "#/capture"; } }, t("capture_into"))));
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

const FORMATS = ["scan", "vector", "text", "svg", "markdown", "docx"];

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
  dialog(t("export"), h("p", {}, t(count === 1 ? "page_1" : "pages_n", { n: count })),
    h("div", { class: "stack formats" }, FORMATS.map((f) => h("button", { class: "row", onclick: save(f) }, t(`x_${f}`), h("small", {}, t(`x_${f}_help`))))),
    wait, h("p", { class: "muted" }, t("export_plain")));
}

// ---------- days and search ----------

// Kept while the app is open, never in the address: that would put it in the browser's history.
// One for each notebook, and 0 for all of them.
const seeks = new Map();
function seekIn(id) {
  if (!seeks.has(id)) seeks.set(id, { words: "", from: "", to: "", todos: false, notebook: "", month: null });
  return seeks.get(id);
}
let lastWords = ""; // To mark them on the page that is opened next.

/** Midnight at the start of a day, in seconds. */
const seconds = (day) => fromIso(day).getTime() / 1000;
const longDay = (day, how) => fromIso(day).toLocaleDateString(language(), how);
/** Whether 3/4 is the third of April here, or the fourth of March. */
const dayFirst = new Intl.DateTimeFormat(navigator.language).formatToParts(new Date()).findIndex((p) => p.type === "day")
  < new Intl.DateTimeFormat(navigator.language).formatToParts(new Date()).findIndex((p) => p.type === "month");

function spanOfDays(from, to) {
  const format = new Intl.DateTimeFormat(language(), { day: "numeric", month: "long", year: "numeric" });
  if (from && to) return from === to ? format.format(fromIso(from)) : format.formatRange(fromIso(from), fromIso(to));
  return t(from ? "since" : "up_to", { day: format.format(fromIso(from || to)) });
}

/** One page in a list. */
function entry(p, { time, date, book } = {}) {
  const opening = p.parts.map(([text]) => text).join("").trim();
  const made = new Date(p.created * 1000);
  const n = book && state.notebooks.find((n) => n.code === p.code);
  const facts = [
    time && made.toLocaleTimeString(language(), { hour: "2-digit", minute: "2-digit" }),
    date && made.toLocaleDateString(language(), { weekday: "short", day: "numeric", month: "short", year: "numeric" }),
    n && (n.title || n.code), !p.code && t("not_filed"),
  ].filter(Boolean).join(" · ");
  const hits = p.parts.some(([, hit]) => hit);
  return h("a", { class: "entry", href: `#/page/${p.id}`, "data-id": String(p.id) },
    p.ready ? h("img", { src: imageUrl(p.id, "thumb"), alt: "", loading: "lazy" }) : h("i", { class: "blank" }),
    h("div", {}, h("strong", {}, p.about || opening.split("\n")[0].slice(0, 70) || (p.code ? pageLabel(p) : t("not_filed"))),
      facts && h("span", { class: "muted" }, facts),
      hits ? h("p", {}, p.parts.map(([text, hit]) => (hit ? h("mark", {}, text) : text))) : p.summary && h("p", { class: "sum" }, p.summary),
      p.todos.length > 0 && h("ul", { class: "todos" }, p.todos.slice(0, 4).map((x) => h("li", {}, x))),
      p.near && h("small", {}, t("near"))),
    p.code && tag(pageLabel(p), p.check ? "unsure" : ""));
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
  let pages = [], redraw = () => {};
  const list = follow(h("div", { class: "found" }), () => pages.map((p) => p.id));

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
  const tools = h("div", { class: "tools" }, fold, sorting, layoutChoice(place, () => redraw()));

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
  const pick = (a, b) => {
    // Now the calendar decides, so a typed date would only be in the way.
    const typed = readDates(input.value, new Date(), dayFirst);
    if (typed) input.value = typed.rest;
    if (!id) $("#nav input").value = input.value;
    [st.from, st.to] = a && b && a > b ? [b, a] : [a, b];
    st.month = null;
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
    redraw = () => draw(want, found);
    redraw();
  });
  const draw = (want, { total, unread }) => {
    // Found pages come in the order in which they fit.
    sorting.hidden = Boolean(want.rest);
    const span = want.from || want.to ? spanOfDays(want.from, want.to) : "";
    const status = h("div", { class: "status" }, h("p", { role: "status" }, h("strong", {}, total ? countPages(total) : t("found_none")), span && ` · ${span}`),
      (span || want.rest || todos.checked) && h("button", { type: "button", class: "quiet", onclick: () => { input.value = ""; todos.checked = false; pick("", ""); } }, t("show_all")));
    const thumbs = liked(`layout-${place}`, "list") === "thumbs";
    const some = (group, how) => (thumbs
      ? h("div", { class: "tiles" }, group.map((p) => tile(p, id ? numberOf(p) : p.code ? pageLabel(p) : t("not_filed"))))
      : h("div", { class: "entries" }, group.map((p) => peek.on(entry(p, { ...how, book: !id }), p))));
    const rows = [];
    if (want.rest || order() === "number") {
      rows.push(some(pages, { date: true }));
    } else {
      const byDay = Map.groupBy(pages, (p) => iso(new Date(p.created * 1000)));
      for (const [day, group] of byDay) {
        rows.push(h("section", { class: "day" }, h("h3", {}, h("b", {}, String(Number(day.slice(8)))),
          h("span", {}, longDay(day, { weekday: "long" })), h("span", {}, longDay(day, { month: "short", year: day.slice(0, 4) === today.slice(0, 4) ? undefined : "numeric" }))),
          some(group, { time: true })));
      }
    }
    list.replaceChildren(status, ...rows,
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
  // Folded away on a phone, where the pages of a notebook matter more.
  controls.open = !id || wideScreen.matches || Boolean(st.words || st.from || st.to || st.todos);
  return { controls, tools, bar, list, input, choose, start: () => { drawFold(); st.month = null; run(); } };
}
const wideScreen = matchMedia("(min-width: 860px)");
wideScreen.addEventListener("change", () => { if (wideScreen.matches) document.querySelectorAll(".seek").forEach((d) => { d.open = true; }); });

async function days() {
  await loadNotebooks();
  const find = finder(0);
  const view = book(null, [], [h("h1", {}, t("days")), find.controls], [find.tools, find.list], "all");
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
      if (mine === turn) stage.replaceChildren(h("p", {}, e instanceof ApiError ? e.message : t("reprocessing")));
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

async function pageView(id) {
  const [p] = await Promise.all([api("GET", `versions/${id}`), loadNotebooks()]);
  const n = p.state === "filed" ? notebook(p.notebook) : null;
  // The pages around this one: those of the list it was opened from, or of its notebook.
  if (!trail?.ids.includes(id)) {
    trail = n ? { ids: (await api("GET", `notebooks/${n.id}`)).pages.map((o) => o.version), from: `#/notebook/${n.id}` }
      : { ids: (await api("GET", "review")).map((o) => o.id), from: "#/review" };
  }
  const { ids, from } = trail;
  drawNav();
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
  const kinds = KINDS.filter(([kind]) => p.ready || kind !== "vector");
  tabs.append(...kinds.map(([kind, label]) => h("button", { "data-kind": kind, onclick: () => look(kind) }, t(label))));
  look(kinds.some(([kind]) => kind === pictureKind) ? pictureKind : "color");
  picture.addEventListener("click", () => enlarge(ids.includes(id) ? ids : [id], id));
  const arrow = (step, name) => h("button", { class: `turn ${name}`, "aria-label": t(name), title: t(name), disabled: !(at >= 0 && ids[at + step]), onclick: () => go(step) }, icon(step < 0 ? "back" : "next"));
  const back = notebook(Number(/^#\/notebook\/(\d+)/.exec(from)?.[1]));
  const pager = h("div", { class: "pager" }, h("a", { href: from }, icon("back"), back ? back.title || back.code : t({ "#/review": "sort", "#/days": "days", "#/capture": "recent" }[from] ?? "notebooks")),
    at >= 0 && ids.length > 1 && h("span", { class: "muted" }, t("place_of", { n: at + 1, all: ids.length })));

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
  const actions = h("div", { class: "actions" },
    !asks && h("button", { class: filed ? "" : "primary", onclick: () => chooseNotebook(id, p.number ?? p.question?.number, async () => { await tick(); show(); }) }, t(filed ? "move" : "choose_notebook")),
    h("button", { onclick: act(async () => {
      const { found } = await api("POST", `versions/${id}/edges`);
      if (!found) return toast(t("whole_unclear"));
      await tick();
      show();
    }) }, t("find_edges")),
    h("button", { onclick: () => adjust(p) }, t("adjust")),
    // A sheet taken as an open book is cut in half, and the other way round.
    h("button", { onclick: act(async () => { await api("POST", `versions/${id}/book`, p.side === "single"); await tick(); show(); }) }, t(p.side === "single" ? "is_book" : "is_page")),
    p.suffix && h("button", { onclick: act(async () => { await api("POST", `versions/${id}/file`, { notebook: p.notebook, number: p.number, new_version: true }); await tick(); show(); }) }, t("same_page", { n: p.number })),
    !n && p.ready && h("button", { onclick: () => exportPages({ pages: [id] }, 1, "page") }, t("export")),
    filed && h("button", { class: "quiet", onclick: act(async () => { await api("POST", `versions/${id}/unsort`); toast(t("undone")); await tick(); show(); }) }, t("undo")),
    !filed && !asks && deleteButton(`versions/${id}`, async () => { await tick(); location.hash = "#/review"; }));
  const view = book(n, [
    n && p.ready && h("button", { onclick: () => exportPages({ pages: [id] }, 1, pageLabel(p)) }, t("export"))],
    [pager, tabs, h("div", { class: "turning" }, picture, arrow(-1, "page_before"), arrow(1, "page_after"))],
    h("div", { class: "stack" },
      h("div", { class: "about-page" }, filed ? tag(pageLabel(p)) : !asks && h("h1", {}, t(p.state === "pending" ? "processing" : p.state === "review" ? "review" : p.state === "discarded" ? "hidden_duplicate" : "q_unsorted")),
        h("p", { class: "muted" }, t("photographed", { date }))),
      incomplete(p) && h("div", { class: "notice stack" }, h("p", {}, t(`whole_${p.whole}`)), h("div", { class: "actions" },
        h("a", { class: "button", href: "#/capture" }, t("retake")),
        h("button", { onclick: act(async () => { await api("POST", `versions/${id}/whole`); show(); }) }, t("whole_fine")))),
      asks && h("div", { class: "asking" }, ask(p, answered)),
      !filed && actions,
      text.box,
      !asks && p.reasons?.length > 0 && [h("h2", {}, t(filed ? "why" : "why_waiting")), reasons(p)],
      filed && actions,
      p.versions.length > 1 && [h("h2", {}, t("versions")), h("ul", { class: "reasons" }, p.versions.map((v, i) =>
        h("li", {}, h("a", { href: `#/page/${v.id}`, "aria-current": v.id === id ? "true" : null }, new Date(v.created * 1000).toLocaleString(language())), i === 0 && ` (${t("current")})`)))]), "page");
  swipes(view, go);
  view.addEventListener("shown", () => {
    turnPages = go;
    text.start();
    if (lastWords && p.ready) api("POST", `versions/${id}/spots`, { query: lastWords }).then(mark, () => {});
    if (p.ready) return;
    refresh = async () => { if ((await api("GET", `versions/${id}`, null, { refresh: true })).ready) show(); };
  });
  return view;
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

async function settings() {
  const s = await api("GET", "settings");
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
      h("button", {}, t("save"))),
    h("div", { class: "stack" }, h("h2", {}, t("read_all")), h("p", {}, t("read_all_help")), readingNow(),
      h("button", { onclick: act(() => readAgain({})) }, t("read_all"))),
    backups(),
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
  sendWaiting();
}

document.addEventListener("keydown", (e) => {
  const step = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
  if (!step || !turnPages || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey || document.querySelector("dialog[open]") || e.target.closest("input, textarea, select")) return;
  turnPages(step);
});
window.addEventListener("hashchange", show);
window.addEventListener("online", tick);
document.addEventListener("visibilitychange", () => { if (!document.hidden) tick(); });
setInterval(() => { if (!document.hidden) tick(); }, 3000);
navigator.serviceWorker?.register("/sw.js");
navigator.storage?.persist?.();

theme();
await loadState();
await show();
sendWaiting();
