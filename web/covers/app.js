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
  el.append(...children.flat(3).filter((c) => c != null && c !== false));
  return el;
}
const $ = (selector) => document.querySelector(selector);

let toastTimer;
function toast(text) {
  $("#toast").textContent = text;
  $("#toast").className = "on";
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => ($("#toast").className = ""), 5000);
}

class Refused extends Error {}

async function api(method, path, body) {
  const raw = body instanceof Blob;
  const headers = { "x-inkognize": "1", ...(body !== undefined && !raw && { "content-type": "application/json" }) };
  const answer = await fetch(`/api/${path}`, { method, headers, body: raw || body === undefined ? body : JSON.stringify(body) }).catch(() => null);
  if (!answer) throw new Refused(t("e_offline"));
  const data = await answer.json().catch(() => ({}));
  if (!answer.ok) throw new Refused(t(data.error ? `e_${data.error}` : "e_internal"));
  return data;
}

/** Run an action from a button: no double taps, and errors are shown. */
const act = (work) => async (event) => {
  event?.preventDefault?.();
  const button = event?.submitter ?? event?.currentTarget;
  if (button) button.disabled = true;
  try {
    await work(event);
  } catch (e) {
    if (!(e instanceof Refused)) console.error(e);
    toast(e instanceof Refused ? e.message : t("e_internal"));
  } finally {
    if (button) button.disabled = false;
  }
};

/** Set CSS variables. A `style` attribute would be refused by the content policy. */
function look(el, values) {
  for (const [key, value] of Object.entries(values)) el.style.setProperty(`--${key}`, value);
  return el;
}
const COLORS = { title: "#211d1d", banner: "#fbf7ea", band: "#211d1d" };

function dialog(title, ...body) {
  const box = h("dialog", { onclose: () => box.remove() }, h("header", {}, h("h2", {}, title),
    h("button", { class: "quiet", type: "button", onclick: () => box.close() }, t("close"))), ...body);
  document.body.append(box);
  box.showModal();
  return box;
}

const field = (label, input, extra = "") => h("label", { class: `field ${extra}` }, h("span", {}, label), input);
const options = (list, now) => list.map((o) => {
  const [value, words] = Array.isArray(o) ? o : [o, o];
  return h("option", { value, selected: value === now }, words);
});
const select = (name, list, now) => h("select", { name }, options(now == null || list.some((o) => (Array.isArray(o) ? o[0] : o) === now) ? list : [now, ...list], now));
const number = (name, value, props = {}) => h("input", { type: "number", name, value: String(value), required: true, ...props });
const fileName = (path) => path.split(/[\\/]/).pop().replace(/\.safetensors$/, "");

// ---------- state ----------

/** Words for ComfyUI, so they are always English. */
const STYLES = {
  none: "", gouache: "Delicate gouache painting", woodblock: "Japanese woodblock print", paper: "Paper cut-out collage with soft shadows", lino: "Bold linocut print",
  riso: "Risograph print with few inks", ink: "Chinese ink wash painting on warm paper", porcelain: "Cobalt blue porcelain painting on glazed white", poster: "Vintage travel poster",
  modern: "Mid-century modern illustration", botanical: "Vintage botanical illustration",
};
let state;
let comfy = null; // null while looking for it
let form;

function usual() {
  const d = structuredClone(comfy?.defaults ?? {});
  return {
    ideas: "", style: "gouache", count: 1, calm: true, with_banner: true, by: "model", workflow: null, setup: null, seed: "",
    cover: d.cover, banner: d.banner, ending: d.ending, calm_words: d.calm, banner_words: d.banner_ending,
  };
}

let keepTimer;
/** Remember the form, so it is the same next time and on other devices. */
function keep() {
  clearTimeout(keepTimer);
  keepTimer = setTimeout(() => api("POST", "settings", { ...state.settings, form }).catch(() => {}), 800);
}

// ---------- the left page ----------

function idea() {
  const box = h("textarea", { rows: "4", placeholder: t("ideas_hint"), "aria-label": t("what"), oninput: (e) => { form.ideas = e.target.value; total(); keep(); } });
  box.value = form.ideas;
  const styles = h("div", { class: "styles", role: "group", "aria-label": t("style") }, Object.keys(STYLES).map((name) =>
    h("button", { type: "button", "aria-pressed": String(form.style === name), onclick: (e) => {
      form.style = name;
      for (const b of styles.children) b.setAttribute("aria-pressed", String(b === e.currentTarget));
      keep();
    } }, t(`s_${name}`))));
  const check = (name) => h("label", { class: "check" }, h("input", { type: "checkbox", checked: form[name], onchange: (e) => { form[name] = e.target.checked; keep(); } }), h("span", {}, t(name)));
  return h("div", { class: "part" }, h("h2", {}, t("what")), box, h("p", { class: "muted" }, t("ideas")), field(t("style"), styles),
    h("label", { class: "field count" }, h("span", {}, t("count")), number("count", form.count, { min: "1", max: "8", oninput: (e) => { form.count = Number(e.target.value); total(); keep(); } })),
    h("div", {}, check("calm"), check("with_banner")));
}

function how() {
  const box = h("div", { class: "part" });
  const draw = () => box.replaceChildren(h("h2", {}, t("how")),
    h("div", { class: "segments", role: "group", "aria-label": t("how") }, ["model", "workflow"].map((by) =>
      h("button", { type: "button", "aria-pressed": String(form.by === by), onclick: () => { form.by = by; keep(); draw(); } }, t(`by_${by}`)))),
    ...(form.by === "model" ? byModel(draw) : byWorkflow(draw)), more(draw));
  draw();
  return box;
}

function byModel(draw) {
  const setups = comfy?.setups ?? [];
  if (!setups.length) return [h("p", { class: "notice" }, comfy ? t(comfy.problem ? "e_comfy" : "e_comfy_models") : t("checking"))];
  const families = [...new Set(setups.map((s) => s.name))];
  const now = form.setup?.unet;
  const list = h("select", { name: "model", onchange: () => { form.setup = { ...setups[Number(list.value)] }; keep(); draw(); } }, families.map((name) =>
    h("optgroup", { label: name }, setups.map((s, i) => s.name === name && h("option", { value: String(i), selected: s.unet === now }, `${fileName(s.unet)} (${t("few", { n: s.steps })})`)))));
  return [field(t("model"), list)];
}

function byWorkflow(draw) {
  if (form.workflow && !state.workflows.includes(form.workflow)) form.workflow = null;
  form.workflow ??= state.workflows[0] ?? null;
  const file = h("input", { type: "file", accept: ".json,application/json", hidden: true, onchange: act(async () => {
    const chosen = file.files[0];
    if (!chosen) return;
    const name = chosen.name.replace(/\.json$/i, "").replace(/[^\p{L}\p{N} \-_()]/gu, " ").trim();
    file.value = "";
    const found = await api("POST", `workflows/${encodeURIComponent(name)}`, chosen);
    state = await api("GET", "state");
    form.workflow = name;
    keep();
    draw();
    toast(t(found.size ? "workflow_added" : "workflow_size"));
  }) });
  const list = state.workflows.length ? h("select", { onchange: (e) => { form.workflow = e.target.value; keep(); } }, options(state.workflows, form.workflow)) : h("p", { class: "muted" }, t("no_workflows"));
  return [state.workflows.length ? field(t("workflow"), list) : list, h("p", { class: "muted" }, t("workflow_help")), file,
    h("div", { class: "actions" }, h("button", { type: "button", onclick: () => file.click() }, t("add_workflow")),
      form.workflow && h("button", { type: "button", class: "quiet", onclick: act(async () => {
        await api("DELETE", `workflows/${encodeURIComponent(form.workflow)}`);
        state = await api("GET", "state");
        draw();
      }) }, t("remove")))];
}

let moreOpen = false;
function more(draw) {
  const s = form.setup;
  const shelf = comfy?.shelf;
  const set = (target, name, asNumber) => (e) => { target[name] = asNumber ? Number(e.target.value) : e.target.value; keep(); };
  const chooser = (label, name, list) => {
    const el = select(name, list.map((f) => [f, /safetensors|[\\/]/.test(f) ? fileName(f) : f]), s[name]);
    el.addEventListener("change", set(s, name));
    return field(t(label), el);
  };
  const size = (label, name) => field(t(label), h("div", { class: "size" },
    number("", form[name][0], { min: "256", max: "2048", step: "16", "aria-label": t("width"), oninput: (e) => { form[name][0] = Number(e.target.value); keep(); } }), "×",
    number("", form[name][1], { min: "256", max: "2048", step: "16", "aria-label": t("height"), oninput: (e) => { form[name][1] = Number(e.target.value); keep(); } })));
  const words = (label, name) => {
    const el = h("textarea", { rows: "2", oninput: set(form, name) });
    el.value = form[name];
    return field(t(label), el, "all");
  };
  const lora = s && shelf && select("lora", [["", t("no_lora")], ...shelf.loras.map((f) => [f, fileName(f)])], s.lora ?? "");
  lora?.addEventListener("change", () => { s.lora = lora.value || null; keep(); });
  const model = form.by === "model" && s && shelf && [
    chooser("clip", "clip", shelf.clips), chooser("kind", "kind", shelf.kinds), chooser("vae", "vae", shelf.vaes),
    field(t("lora"), lora), field(t("strength"), number("", s.strength, { min: "-2", max: "2", step: "0.05", oninput: set(s, "strength", true) })),
    field(t("steps"), number("", s.steps, { min: "1", max: "100", oninput: set(s, "steps", true) })), field(t("cfg"), number("", s.cfg, { min: "0", max: "30", step: "0.1", oninput: set(s, "cfg", true) })),
    chooser("sampler", "sampler", shelf.samplers), chooser("scheduler", "scheduler", shelf.schedulers)];
  return h("details", { open: moreOpen, ontoggle: (e) => (moreOpen = e.target.open) }, h("summary", {}, t("more")), h("div", {},
    h("div", { class: "fields" }, model, size("cover_size", "cover"), size("banner_size", "banner"),
      field(t("seed"), h("input", { type: "number", min: "0", max: "4294967295", placeholder: t("seed_hint"), value: String(form.seed), oninput: set(form, "seed") })),
      words("ending", "ending"), words("calm_words", "calm_words"), words("banner_words", "banner_words")),
    h("div", {}, h("button", { type: "button", onclick: () => {
      const { ideas, style, count, by, workflow } = form;
      form = { ...usual(), ideas, style, count, by, workflow };
      const same = comfy?.setups?.find((x) => x.unet === s?.unet) ?? comfy?.setups?.[0];
      form.setup = same ? { ...same } : null;
      keep();
      draw();
    } }, t("reset")))));
}

function programs() {
  const s = state.settings;
  const address = (name) => field(t(name), h("input", { value: s[name], spellcheck: "false", oninput: (e) => (s[name] = e.target.value) }));
  const check = (name) => h("label", { class: "check" }, h("input", { type: "checkbox", checked: s[name], onchange: (e) => (s[name] = e.target.checked) }), h("span", {}, t(name)));
  return h("details", { open: Boolean(comfy?.problem) }, h("summary", {}, t("programs")), h("div", {},
    address("comfy_url"), address("ollama_url"), h("div", {}, check("wait"), check("free")),
    h("div", {}, h("button", { type: "button", onclick: act(async () => {
      await api("POST", "settings", { ...s, form });
      toast(t("saved"));
      await findComfy();
    }) }, t("save")))));
}

const lines = () => form.ideas.split("\n").map((l) => l.trim()).filter(Boolean);
const sum = h("span", { class: "muted" });
function total() {
  const n = lines().length * Math.min(8, Math.max(1, form.count || 1));
  sum.textContent = n ? t(n === 1 ? "total_1" : "total", { n }) : "";
}

const randomSeed = () => crypto.getRandomValues(new Uint32Array(1))[0];
const paint = act(async () => {
  const count = Math.min(8, Math.max(1, form.count || 1));
  const model = form.by === "model";
  const orders = lines().flatMap((idea) => Array.from({ length: count }, (_, i) => ({
    idea, style: STYLES[form.style], ending: form.ending, calm: form.calm ? form.calm_words : "", banner_ending: form.banner_words,
    cover: form.cover, banner: form.with_banner ? form.banner : null,
    seed: form.seed === "" ? randomSeed() : (Number(form.seed) + i) % 2 ** 32,
    setup: model ? form.setup : null, workflow: model ? null : form.workflow ?? "",
  })));
  if (!orders.length) throw new Refused(t("e_no_idea"));
  await api("POST", "paint", orders);
  toast(t("ordered"));
  await refresh();
});

// ---------- the right page ----------

function queue() {
  return state.jobs.length > 0 && [h("h2", {}, t("queue")), h("ul", { class: "queue" }, state.jobs.map((job) => {
    const failed = job.state === "failed";
    const says = failed ? [t(`e_${job.error}`), job.detail].filter(Boolean).join(" ") : t({ cover: "painting_cover", banner: "painting_banner" }[job.state] ?? job.state);
    return h("li", { class: failed ? "failed" : ["cover", "banner"].includes(job.state) ? "now" : "" }, h("p", {}, job.order.idea), h("small", {}, says),
      h("div", {}, failed && h("button", { type: "button", class: "quiet", onclick: act(async () => { await api("POST", `jobs/${job.id}`); await refresh(); }) }, t("retry")),
        h("button", { type: "button", class: "quiet", onclick: act(async () => { await api("DELETE", `jobs/${job.id}`); await refresh(); }) }, t(failed ? "dismiss" : "stop"))));
  }))];
}

const pictureOf = (c, which) => `/pictures/${c.id}-${which}.jpg${which === "banner" ? `?${c.banner}` : ""}`;
function face(c, title) {
  return look(h("span", { class: "cover" }, h("span", { class: "face" }, h("img", { src: pictureOf(c, "cover"), alt: "", loading: "lazy" }), title && h("strong", {}, h("span", {}, title)))), COLORS);
}

function wall() {
  if (!state.covers.length) return h("div", { class: "empty" }, h("h2", {}, t("none")), h("p", {}, t("none_sub")));
  return [h("h2", {}, t("your_covers")), h("div", { class: "covers shelf" }, state.covers.map((c) =>
    h("button", { type: "button", onclick: () => open(c) }, face(c), h("small", {}, c.order.idea)))),
  h("small", {}, t("folder", { folder: state.folder }))];
}

function open(c) {
  const o = c.order;
  const slug = o.idea.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "-").slice(0, 40).replace(/^-|-$/g, "") || "cover";
  const save = (which) => h("a", { href: pictureOf(c, which), download: `${slug}-${which}.jpg` }).click();
  const again = (part) => act(async () => { await api("POST", `covers/${c.id}/again`, part); box.close(); toast(t("ordered")); await refresh(); });
  const actions = h("div", { class: "actions" },
    h("button", { class: "primary", onclick: () => { save("cover"); if (c.banner) setTimeout(() => save("banner"), 300); } }, t("download")),
    h("button", { onclick: again("both") }, t("again")), h("button", { onclick: again("banner") }, t("again_banner")),
    h("button", { onclick: () => {
      form = { ...form, ideas: o.idea, style: Object.keys(STYLES).find((k) => STYLES[k] === o.style) ?? "none", seed: String(o.seed), count: 1, cover: [...o.cover], banner: [...(o.banner ?? form.banner)],
        with_banner: Boolean(o.banner), calm: Boolean(o.calm), calm_words: o.calm || form.calm_words, ending: o.ending, banner_words: o.banner_ending, by: o.workflow ? "workflow" : "model", workflow: o.workflow ?? form.workflow, setup: o.setup ? { ...o.setup } : form.setup };
      keep();
      box.close();
      show();
      scrollTo(0, 0);
    } }, t("use_again")),
    h("button", { class: "quiet bad", onclick: () => {
      const sure = dialog(t("del"), h("p", {}, t("del_sure")), h("div", { class: "actions" },
        h("button", { class: "primary", onclick: act(async () => { await api("DELETE", `covers/${c.id}`); sure.close(); box.close(); toast(t("deleted")); await refresh(); }) }, t("del_yes")),
        h("button", { onclick: () => sure.close() }, t("keep"))));
    } }, t("del")));
  const preview = h("div", { class: "design-preview shown" }, face(c, t("title_here")), c.banner
    ? look(h("div", { class: "banner" }, h("img", { class: "banner-art", src: pictureOf(c, "banner"), alt: "" }), h("span", { class: "plate" }, t("title_here"))), COLORS)
    : h("p", { class: "banner none muted" }, t("no_banner")));
  const box = dialog(o.idea, h("div", { class: "design" }, preview, h("div", { class: "stack" },
    actions, h("p", { class: "muted" }, t("use_in")),
    h("dl", {}, h("dt", {}, t("made_with")), h("dd", {}, o.workflow ?? `${fileName(o.setup.unet)}, ${t("few", { n: o.setup.steps })}`), h("dt", {}, t("used_seed")), h("dd", {}, String(o.seed)),
      h("dt", {}, t("description")), h("dd", { class: "words-used" }, [o.idea, o.style].filter(Boolean).join(". "))))));
  box.classList.add("designer");
}

// ---------- the page ----------

let drawn;
const right = h("div", { class: "leaf right" });
async function refresh() {
  const settings = state?.settings;
  state = await api("GET", "state");
  // What is being typed stays.
  if (settings) state.settings = settings;
  const now = JSON.stringify([language(), state.jobs, state.covers]);
  if (now === drawn) return;
  drawn = now;
  right.replaceChildren(...[queue(), wall()].flat().filter(Boolean));
}

function top() {
  const appearance = localStorage.getItem("theme") ?? "auto";
  document.documentElement.style.colorScheme = appearance === "auto" ? "" : appearance;
  const ready = comfy && !comfy.problem;
  $("#top").replaceChildren(h("strong", {}, "墨識 ", t("covers")),
    h("div", { class: "status", role: "status" }, h("span", { class: `dot ${ready ? "on" : ""}`, hidden: !comfy }),
      h("span", {}, comfy ? t(ready ? "comfy_on" : "comfy_off") : t("checking")), comfy?.problem && h("button", { class: "quiet", onclick: act(findComfy) }, t("try_again"))),
    h("select", { "aria-label": t("language"), onchange: (e) => { setLanguage(e.target.value); drawn = null; show(); refresh(); } }, options([["en", "English"], ["zh-Hant", "繁體中文"]], language())),
    h("select", { "aria-label": t("theme"), onchange: (e) => { localStorage.setItem("theme", e.target.value); top(); } }, options([["auto", t("auto")], ["light", t("light")], ["dark", t("dark")]], appearance)));
}

async function findComfy() {
  comfy = null;
  top();
  comfy = await api("GET", "comfy");
  const first = usual();
  for (const key in first) if (form[key] === undefined || form[key] === null) form[key] = first[key];
  // A model that was deleted from ComfyUI can't be chosen any more.
  const setups = comfy.setups ?? [];
  if (setups.length && !setups.some((s) => s.unet === form.setup?.unet)) form.setup = { ...setups[0] };
  show();
}

function show() {
  top();
  const picture = () => h("img", { class: "banner-art", src: "/banner.webp", alt: "" });
  const left = h("div", { class: "leaf left" }, h("form", { novalidate: true, onsubmit: paint }, idea(), h("div", { class: "go" }, h("button", { class: "primary" }, t("paint")), sum), how(), programs()));
  total();
  const frame = look(h("div", { class: "frame" }, h("header", { class: "banner" }, picture(), h("h1", { class: "plate" }, t("covers"))),
    h("div", { class: "leaves" }, left, right), h("div", { class: "banner low", "aria-hidden": "true" }, picture())), { title: "#16365c", banner: "#f4f0e6", band: "#d9583f" });
  $("#main").replaceChildren(h("section", { class: "book" }, frame));
}

async function begin() {
  try {
    await refresh();
  } catch {
    toast(t("e_offline"));
    return setTimeout(begin, 3000);
  }
  form = { ideas: "", style: "gouache", count: 1, seed: "", calm: true, with_banner: true, by: "model", ...state.settings.form };
  await act(findComfy)();
  const poll = async () => {
    if (!document.hidden) await refresh().catch(() => {});
    setTimeout(poll, state.jobs.some((j) => j.state !== "failed") ? 1500 : 5000);
  };
  poll();
}
top();
begin();
