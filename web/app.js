import * as camera from "/camera.js";
import { language, setLanguage, t } from "/text.js";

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
const pageLabel = (code, number) => (number ? `${code}-${number}` : code);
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

// ---------- state and navigation ----------

const state = { reading: 0, reading_seconds: 0, again: 0, ready: true, normal: true, recovery: "none", open: false, online: true, review: 0, notebooks: [], next: null };
let batch = null; // Notebook being captured, or null.
let spread = localStorage.getItem("spread") === "1";
let refresh = null; // Updates the current screen, if it can.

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

const screens = { capture, review, search, notebooks: shelf, settings };

function drawNav() {
  const here = location.hash.slice(2).split("/")[0] || "capture";
  const nav = $("#nav");
  nav.hidden = !state.open && state.online;
  nav.replaceChildren(
    h("div", { class: "seal", "aria-hidden": "true" }, "墨識"),
    ...Object.keys(screens).map((name) =>
      h("a", { href: `#/${name}`, "aria-current": here === name || (here === "notebook" && name === "notebooks") ? "page" : null },
        t(name), name === "review" && state.review > 0 && h("b", {}, String(state.review)))),
  );
}

let turn = 0;
async function show() {
  const mine = ++turn;
  camera.stop();
  refresh = null;
  document.querySelectorAll("dialog").forEach((d) => d.close());
  drawNav();
  const [name, id] = location.hash.slice(2).split("/");
  let view;
  try {
    if (!state.online) view = await capture();
    else if (!state.ready) view = setup();
    else if (!state.open) view = unlock();
    else if (name === "notebook") view = await notebookPages(Number(id));
    else if (name === "page") view = await pageView(Number(id));
    else view = await (screens[name] ?? capture)();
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
  return h("section", { class: "gate" }, h("div", { class: "seal big", "aria-hidden": "true" }, "墨識"), h("h1", {}, title), intro && h("p", {}, intro),
    !state.normal && h("p", { class: "notice" }, t("testing")), ...rest);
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
  if (!active().length) location.hash = "#/notebooks";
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
      const query = new URLSearchParams({ client_id: photo.id, spread: String(photo.spread) });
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
  const list = h("div", { class: "strip" });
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
  if (p.state === "filed") where = tag(pageLabel(p.code, p.number), p.check ? "unsure" : "");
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

function cover(n) {
  return h("span", { class: "cover" }, n.cover ? h("img", { src: `/api/notebooks/${n.id}/cover`, alt: "", loading: "lazy" }) : null, tag(n.code));
}

function covers(list, choose) {
  return h("div", { class: "covers" }, list.map((n) => h("button", { onclick: act(() => choose(n)) }, cover(n), h("span", {}, n.title || "\u00a0"))));
}

const numberInput = (value) =>
  h("input", { type: "number", name: "number", min: "1", max: "9999", inputmode: "numeric", value: value ? String(value) : null, placeholder: t("optional") });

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
  const view = h("section", {}, h("h1", {}, t("review")));
  if (!list.length) {
    view.append(h("div", { class: "empty" }, h("h2", {}, t("review_empty")), h("p", {}, t("review_empty_sub"))));
  }
  view.append(...list.map(question));
  return view;
}

function question(p) {
  const card = h("article", { class: "question" });
  const done = async () => {
    card.remove();
    await tick();
    if (!main.querySelector(".question")) show();
  };
  const q = p.question ?? {};
  const candidates = (q.candidates ?? []).map(notebook).filter(Boolean);
  const other = h("button", { onclick: () => chooseNotebook(p.id, q.number ?? p.number, done) }, t("other_notebook"));
  const later = h("button", { class: "quiet", onclick: act(async () => { await api("POST", `versions/${p.id}/unsort`); done(); }) }, t("later"));
  const remove = p.state === "filed" ? null : deleteButton(`versions/${p.id}`, done);
  const body = h("div", { class: "stack" });

  if (p.state === "filed") {
    add(body, h("h2", {}, t("q_check", { code: pageLabel(p.code, p.number) })), h("p", {}, t("q_check_sub")), reasons(p),
      h("div", { class: "actions" }, h("button", { class: "primary", onclick: act(async () => { await api("POST", `versions/${p.id}/confirm`); done(); }) }, t("yes_right")), other));
  } else if (q.kind === "taken" && candidates.length) {
    add(body, h("h2", {}, tag(candidates[0].code), " ", t("q_taken", { n: q.number })), h("p", {}, t(q.alike ? "q_taken_alike" : "q_taken_other")),
      taken(p.id, q.existing, candidates[0].id, q.number, done), h("div", { class: "actions" }, other, later, remove));
    card.append(body);
    return card;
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
  card.append(h("a", { class: "photo", href: `#/page/${p.id}` }, p.ready && h("img", { src: imageUrl(p.id, "color"), alt: "", loading: "lazy" })), body);
  return card;
}

function reasons(p) {
  return h("ul", { class: "reasons" }, (p.reasons ?? []).map((r) => h("li", {}, t(`r_${r.key}`, { d: r.detail }))));
}

// ---------- notebooks ----------

async function shelf() {
  await loadNotebooks();
  const add = h("button", { class: "primary", onclick: () => notebookForm({}) }, t("add_notebook"));
  if (!state.notebooks.length) {
    return h("section", {}, h("h1", {}, t("notebooks")), h("div", { class: "empty" }, h("h2", {}, t("shelf_empty")), h("p", {}, t("shelf_empty_sub")), add));
  }
  return h("section", { "data-wide": "1" }, h("div", { class: "head" }, h("h1", {}, t("notebooks")), add),
    h("div", { class: "covers shelf" }, state.notebooks.map((n) => h("a", { href: `#/notebook/${n.id}`, class: n.archived ? "old" : "" }, cover(n),
      h("strong", {}, n.title || n.code), h("small", {}, n.archived ? t("archived") : t(n.pages === 1 ? "page_1" : "pages_n", { n: n.pages }))))));
}

/** Register a notebook, or change an existing one. */
function notebookForm({ id, code, title = "" }) {
  const photo = (name) => h("input", { type: "file", name, accept: PHOTOS });
  const save = act(async (event) => {
    const form = new FormData(event.target);
    // Kept across attempts, so a failed photo doesn't register a second notebook.
    if (id) await api("PATCH", `notebooks/${id}`, { title: form.get("title") });
    else id = (await api("POST", "notebooks", { title: form.get("title"), code: code ?? null })).id;
    for (const name of ["cover", "inside"]) {
      if (form.get(name)?.size) await api("PUT", `notebooks/${id}/${name}`, form.get(name));
    }
    box.close();
    await tick();
    show();
  });
  const shown = code ?? state.next;
  const box = dialog(id ? t("edit") : t("add_notebook"), h("form", { class: "stack", onsubmit: save },
    !id && h("div", { class: "newcode" }, h("p", {}, t("next_code")), tag(shown, "huge")),
    field(t("title"), h("input", { name: "title", value: title, maxlength: "120", placeholder: t("title_hint"), autocomplete: "off" })),
    field(t("cover_photo"), photo("cover")), field(t("inside_photo"), photo("inside"), t("inside_help")),
    h("button", { class: "primary" }, t("save"))));
}

async function notebookPages(id) {
  const [{ pages, missing }] = await Promise.all([api("GET", `notebooks/${id}`), loadNotebooks()]);
  const n = notebook(id);
  // Tapping a page opens it, or chooses it while `chosen` is a set.
  let chosen = null;
  const list = h("div", { class: "pages" }, pages.map((p) => h("a", { href: `#/page/${p.version}`, onclick: (e) => {
    if (!chosen) return;
    e.preventDefault();
    if (!chosen.delete(p.version)) chosen.add(p.version);
    drawChoice();
  } }, p.thumb ? h("img", { src: imageUrl(p.version, "thumb"), alt: "", loading: "lazy" }) : h("i", { class: "blank" }),
    h("span", { class: p.check ? "bad" : "" }, p.number ? String(p.number) : t("no_number"), p.versions > 1 && ` ×${p.versions}`))));
  const bar = h("div", { class: "actions" });
  const choose = (next) => { chosen = next; drawChoice(); };
  const drawChoice = () => {
    [...list.children].forEach((a, i) => {
      if (chosen) a.setAttribute("aria-pressed", String(chosen.has(pages[i].version)));
      else a.removeAttribute("aria-pressed");
    });
    bar.replaceChildren(...(chosen ? [
      h("button", { class: "primary", disabled: !chosen.size, onclick: act(() => readAgain({ pages: [...chosen] }, () => choose(null))) }, t("read_chosen", { n: chosen.size })),
      h("button", { onclick: () => choose(new Set(chosen.size === pages.length ? [] : pages.map((p) => p.version))) }, t(chosen.size === pages.length ? "choose_none" : "choose_all")),
      h("button", { disabled: !chosen.size, onclick: () => exportPages({ pages: [...chosen] }, chosen.size, n.code) }, t("export_n", { n: chosen.size })),
      h("button", { class: "quiet", onclick: () => choose(null) }, t("cancel")),
    ] : [
      h("button", { onclick: () => choose(new Set()) }, t("choose_pages")),
      h("button", { onclick: act(() => readAgain({ notebook: id })) }, t("read_notebook")),
      h("button", { onclick: () => exportPages({ notebook: id }, pages.length, `${n.code} ${n.title}`.trim()) }, t("export_notebook")),
    ]));
  };
  drawChoice();
  const ranges = missing.map(([a, b]) => (a === b ? a : `${a}–${b}`)).join(", ");
  return h("section", { "data-wide": "1" },
    h("div", { class: "head" }, h("h1", {}, tag(n.code), " ", n.title),
      h("div", { class: "actions" },
        !n.archived && h("button", { class: "primary", onclick: () => { batch = n; location.hash = "#/capture"; } }, t("capture_into")),
        h("button", { onclick: () => notebookForm(n) }, t("edit")),
        h("button", { class: "quiet", onclick: act(async () => { await api("PATCH", `notebooks/${id}`, { archived: !n.archived }); show(); }) }, t(n.archived ? "unarchive" : "archive")))),
    !n.paper && h("p", { class: "notice" }, t("paper_missing")),
    ranges && h("p", { class: "muted" }, t("missing", { list: ranges })),
    readingNow(),
    pages.length ? [bar, list] : h("p", { class: "empty" }, t("notebook_empty")));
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

// ---------- search ----------

// Kept while the app is open, never in the address: that would put it in the browser's history.
let sought = { query: "", notebook: "", from: "", to: "", todos: false };

async function search() {
  await loadNotebooks();
  const input = h("input", { type: "search", value: sought.query, placeholder: t("search_hint"), "aria-label": t("search"), autocomplete: "off", spellcheck: "false", enterkeyhint: "search" });
  const where = h("select", { "aria-label": t("search_in") }, h("option", { value: "" }, t("all_notebooks")),
    state.notebooks.map((n) => h("option", { value: String(n.id), selected: String(n.id) === sought.notebook }, `${n.code} ${n.title}`)));
  const from = h("input", { type: "date", value: sought.from });
  const to = h("input", { type: "date", value: sought.to });
  const todos = h("input", { type: "checkbox", checked: sought.todos });
  /** Midnight at the start of a day, in seconds. */
  const day = (value, plus = 0) => {
    if (!value) return null;
    const [y, m, d] = value.split("-").map(Number);
    return new Date(y, m - 1, d + plus).getTime() / 1000;
  };
  const list = h("div", { class: "results", role: "status" });
  let asked = 0, timer;
  const run = act(async () => {
    const mine = ++asked;
    sought = { query: input.value, notebook: where.value, from: from.value, to: to.value, todos: todos.checked };
    if (!input.value.trim() && !from.value && !to.value && !todos.checked) return list.replaceChildren(h("p", { class: "muted" }, t("search_help")));
    const { pages, total, unread } = await api("POST", "search", { query: sought.query, notebook: Number(where.value) || null, from: day(from.value), to: day(to.value, 1), todos: todos.checked });
    if (mine !== asked) return; // A newer search is on its way.
    list.replaceChildren(
      h("p", { class: "muted" }, t(total === 0 ? "found_none" : total === 1 ? "found_1" : "found_n", { n: total }), unread > 0 && ` ${t("still_reading", { n: unread })}`),
      ...pages.map((p) => h("a", { class: "result", href: `#/page/${p.id}` },
        p.ready ? h("img", { src: imageUrl(p.id, "thumb"), alt: "", loading: "lazy" }) : h("i", { class: "blank" }),
        h("div", {}, h("p", {}, p.code ? tag(pageLabel(p.code, p.number)) : t("not_filed"), " ", p.about || p.title),
          h("p", {}, p.parts.map(([text, hit]) => (hit ? h("mark", {}, text) : text))),
          todos.checked && h("ul", { class: "todos" }, p.todos.map((x) => h("li", {}, x))),
          p.near && h("small", {}, t("near"))))));
  });
  input.addEventListener("input", () => { clearTimeout(timer); timer = setTimeout(run, 250); });
  for (const x of [where, from, to, todos]) x.addEventListener("change", run);
  const view = h("section", {}, h("h1", {}, t("search")),
    h("form", { class: "searchbar", onsubmit: (e) => { e.preventDefault(); clearTimeout(timer); run(); input.blur(); } }, input, where,
      h("details", { open: Boolean(sought.from || sought.to || sought.todos) }, h("summary", {}, t("filters")),
        h("div", { class: "filters" }, field(t("date_from"), from), field(t("date_to"), to), h("label", { class: "check" }, todos, t("with_todos"))))), list);
  view.addEventListener("shown", () => { run(); if (!sought.query) input.focus(); });
  return view;
}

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

async function pageView(id) {
  const [p] = await Promise.all([api("GET", `versions/${id}`), loadNotebooks()]);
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
    shown = kind;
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
  const kinds = [["color", "clean"], ["contrast", "contrast"], ...(p.ready ? [["vector", "vector"]] : []), ["original", "original"]];
  tabs.append(...kinds.map(([kind, label]) => h("button", { "data-kind": kind, onclick: () => look(kind) }, t(label))));
  look("color");

  const text = writing(id, p.text, showLine);
  const filed = p.state === "filed";
  const date = new Date(p.created * 1000).toLocaleString(language());
  const view = h("section", { class: "page", "data-wide": "1" },
    h("div", {}, tabs, picture),
    h("div", { class: "stack" },
      filed ? h("h1", {}, h("a", { href: `#/notebook/${p.notebook}` }, tag(pageLabel(p.code, p.number))), " ", p.title) : h("h1", {}, t(p.state === "pending" ? "processing" : p.state === "review" ? "review" : p.state === "discarded" ? "hidden_duplicate" : "q_unsorted")),
      h("p", { class: "muted" }, t("photographed", { date })),
      h("div", { class: "actions" },
        h("button", { class: "primary", onclick: () => chooseNotebook(id, p.number ?? p.question?.number, async () => { await tick(); show(); }) }, t(filed ? "move" : "choose_notebook")),
        h("button", { onclick: act(async () => {
          const { found } = await api("POST", `versions/${id}/edges`);
          if (!found) return toast(t("whole_unclear"));
          await tick();
          show();
        }) }, t("find_edges")),
        p.ready && h("button", { onclick: () => exportPages({ pages: [id] }, 1, pageLabel(p.code, p.number) || "page") }, t("export")),
        h("button", { class: "quiet", onclick: () => adjust(p) }, t("adjust")),
        filed && h("button", { onclick: act(async () => { await api("POST", `versions/${id}/unsort`); toast(t("undone")); await tick(); show(); }) }, t("undo")),
        !filed && deleteButton(`versions/${id}`, async () => { await tick(); location.hash = "#/review"; })),
      incomplete(p) && h("div", { class: "notice stack" }, h("p", {}, t(`whole_${p.whole}`)), h("div", { class: "actions" },
        h("a", { class: "button", href: "#/capture" }, t("retake")),
        h("button", { onclick: act(async () => { await api("POST", `versions/${id}/whole`); show(); }) }, t("whole_fine")))),
      text.box,
      p.reasons?.length && [h("h2", {}, t(filed ? "why" : "why_waiting")), reasons(p)],
      p.versions.length > 1 && [h("h2", {}, t("versions")), h("ul", { class: "reasons" }, p.versions.map((v, i) =>
        h("li", {}, h("a", { href: `#/page/${v.id}`, "aria-current": v.id === id ? "true" : null }, new Date(v.created * 1000).toLocaleString(language())), i === 0 && ` (${t("current")})`)))]));
  view.addEventListener("shown", () => {
    text.start();
    if (sought.query.trim() && p.ready) api("POST", `versions/${id}/spots`, { query: sought.query }).then(mark, () => {});
    if (p.ready) return;
    refresh = async () => { if ((await api("GET", `versions/${id}`, null, { refresh: true })).ready) show(); };
  });
  return view;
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
  const area = h("div", { class: "adjust" }, h("img", { src: imageUrl(p.id, "original"), alt: "" }), svg);
  const draw = () => {
    shape.setAttribute("points", quad.map((c) => c.join(",")).join(" "));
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
  const box = dialog(t("adjust"), h("p", {}, t("adjust_help")), h("div", { class: "center" }, area),
    h("div", { class: "actions" },
      // Naming the next corner "top left" turns the page a quarter to the right.
      h("button", { onclick: () => { quad = [quad[3], ...quad.slice(0, 3)]; draw(); } }, t("rotate")),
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

window.addEventListener("hashchange", show);
window.addEventListener("online", tick);
document.addEventListener("visibilitychange", () => { if (!document.hidden) tick(); });
setInterval(() => { if (!document.hidden) tick(); }, 3000);
navigator.serviceWorker?.register("/sw.js");
navigator.storage?.persist?.();

await loadState();
await show();
sendWaiting();
