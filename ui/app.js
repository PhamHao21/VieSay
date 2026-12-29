"use strict";
/* ---------- tiện ích ---------- */
const token = new URLSearchParams(location.search).get("t") || "";
const $ = (id) => document.getElementById(id);
const S = { view: "text", voices: [], settings: {}, history: [], drafts: {}, music: [], jobs: [], engine: {}, update: {}, limits: {},
  now: null, filter: { q: "", gender: "", region: "", style: "" }, historyQ: "", historyMax: 60, parsed: {} };

function h(tag, props, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (v == null || v === false) continue;
    if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "class") el.className = v;
    else if (k in el && typeof v !== "string") el[k] = v;
    else if (k === "value") el.value = v;
    else el.setAttribute(k, v === true ? "" : v);
  }
  el.append(...kids.flat(9).filter((x) => x != null && x !== false));
  return el;
}
function icon(name) {
  const s = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  const u = document.createElementNS("http://www.w3.org/2000/svg", "use");
  u.setAttribute("href", "#i-" + name);
  s.setAttribute("aria-hidden", "true");
  s.append(u);
  return s;
}
const iconBtn = (name, label, onclick, props = {}) =>
  h("button", { class: "icon " + (props.class || ""), title: label, "aria-label": label, onclick, disabled: props.disabled }, icon(name));
const btn = (label, onclick, cls = "", ic, props = {}) =>
  h("button", { class: "btn " + cls, onclick, ...props }, ic && icon(ic), h("span", { class: props.opt ? "opt-label" : null }, label));

async function api(path, { body, file, query } = {}) {
  const url = "/api/" + path + (query ? "?" + new URLSearchParams(query) : "");
  const post = body !== undefined || file !== undefined;
  let r;
  try {
    r = await fetch(url, { method: post ? "POST" : "GET", headers: { "X-Token": token }, body: file ?? (post ? JSON.stringify(body) : undefined) });
  } catch { throw new Error("Mất kết nối với phần xử lý. Hãy đóng rồi mở lại ứng dụng."); }
  const data = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(data.error || "Có lỗi xảy ra.");
  return data;
}
const media = (kind, key) => `/media/${kind}/${encodeURIComponent(key)}?t=${encodeURIComponent(token)}`;
const guard = (fn) => async (...a) => { try { return await fn(...a); } catch (e) { toast(e.message, { bad: true }); } };
const post = (path, body = {}) => api(path, { body });

function toast(text, { bad, action, run } = {}) {
  const el = h("div", { class: "toast" + (bad ? " bad" : "") }, h("span", {}, text),
    action && h("button", { onclick: () => { el.remove(); run(); } }, action),
    h("button", { "aria-label": "Đóng thông báo", onclick: () => el.remove() }, icon("x")));
  $("toasts").append(el);
  while ($("toasts").children.length > 4) $("toasts").firstChild.remove();
  setTimeout(() => el.remove(), bad ? 9000 : 5500);
}
const clock = (s) => {
  s = Math.max(0, Math.round(s || 0));
  const m = Math.floor(s / 60), hh = Math.floor(m / 60);
  return (hh ? hh + ":" + String(m % 60).padStart(2, "0") : m) + ":" + String(s % 60).padStart(2, "0");
};
const span = (s) => s < 60 ? Math.max(1, Math.round(s)) + " giây" : s < 3600 ? Math.round(s / 60) + " phút" : (s / 3600).toFixed(1).replace(".", ",") + " giờ";
const count = (n) => n.toLocaleString("vi-VN");
const fold = (s) => s.normalize("NFD").replace(/[\u0300-\u036f]/g, "").replace(/đ/gi, "d").toLowerCase();
const debounce = (fn, ms) => { let t; return (...a) => { clearTimeout(t); t = setTimeout(() => fn(...a), ms); }; };

const saveSettings = guard(async (patch) => {
  Object.assign(S.settings, patch);
  S.settings = (await post("settings", patch)).settings;
});
const saveSoon = debounce(() => { const p = pending; pending = {}; saveSettings(p); }, 350);
let pending = {};
const later = (patch) => { Object.assign(S.settings, patch); Object.assign(pending, patch); saveSoon(); };

/* ---------- sóng âm ---------- */
const css = (name) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();
function wave(canvas, peaks, part, colorOn = "--accent", colorOff = "--line-strong") {
  const w = canvas.clientWidth, ht = canvas.clientHeight, dpr = devicePixelRatio || 1;
  if (!w || !ht) return;
  if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(ht * dpr)) { canvas.width = Math.round(w * dpr); canvas.height = Math.round(ht * dpr); }
  const g = canvas.getContext("2d");
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.clearRect(0, 0, w, ht);
  const step = 5, n = Math.floor(w / step), on = css(colorOn), off = css(colorOff);
  for (let i = 0; i < n; i++) {
    const a = Math.floor(i / n * peaks.length), b = Math.max(a + 1, Math.floor((i + 1) / n * peaks.length));
    const p = Math.max(0, ...peaks.slice(a, b)), y = Math.max(3, p * ht);
    g.fillStyle = (i + 0.5) / n <= part ? on : off;
    g.beginPath(); g.roundRect(i * step, (ht - y) / 2, 3, y, 1.5); g.fill();
  }
}

/* ---------- giọng ---------- */
const voice = (id) => S.voices.find((v) => v.id === id);
const tint = (id) => "t" + [...id].reduce((a, c) => a + c.codePointAt(0), 0) % 6;
const initials = (id) => { const p = id.split(" "); return ((p.length > 1 ? p.at(-2)[0] : "") + p.at(-1)[0]).toUpperCase(); };
const avatar = (id, small) => h("span", { class: `ava ${tint(id)}${small ? " s" : ""}`, "aria-hidden": "true" }, initials(id));
const describe = (v) => v ? [v.gender, v.region && "miền " + v.region, v.style].filter(Boolean).join(", ") : "Không còn giọng này";

const sample = $("sample");
let sampling = "";
function playSample(id) {
  if (sampling === id) { sample.pause(); return; }
  audio.pause();
  sampling = id;
  sample.src = media("sample", id);
  sample.play().catch(() => { sampling = ""; markSample(); toast("Chưa có câu nghe thử cho giọng này.", { bad: true }); });
  markSample();
}
function markSample() {
  for (const b of document.querySelectorAll("[data-sample]")) {
    const on = b.dataset.sample === sampling;
    b.querySelector("use").setAttribute("href", on ? "#i-stop" : "#i-play");
    b.setAttribute("aria-label", (on ? "Dừng " : "Nghe thử ") + b.dataset.sample);
  }
}
for (const e of ["ended", "pause"]) sample.addEventListener(e, () => { sampling = ""; markSample(); });
const sampleBtn = (id) => {
  const b = h("button", { class: "icon", title: "Nghe thử", "aria-label": "Nghe thử " + id, "data-sample": id, onclick: (e) => { e.stopPropagation(); playSample(id); } }, icon(sampling === id ? "stop" : "play"));
  return b;
};
function toggleFav(id) {
  const f = S.settings.favorites, next = f.includes(id) ? f.filter((x) => x !== id) : [...f, id];
  later({ favorites: next });
}

/* danh sách giọng có lọc, dùng chung cho trang Giọng đọc và hộp chọn giọng */
function voiceBrowser(selected, onpick, inDialog) {
  const F = S.filter, list = h("div");
  const chips = (key, all, values) => h("div", { class: "seg", role: "group", "aria-label": all },
    ["", ...values].map((v) => h("button", { "aria-pressed": String(F[key] === v), onclick: (e) => {
      F[key] = v;
      for (const b of e.currentTarget.parentNode.children) b.setAttribute("aria-pressed", String(b === e.currentTarget));
      draw();
    } }, v || all)));
  const draw = () => {
    const fav = S.settings.favorites, q = fold(F.q);
    const hit = S.voices.filter((v) => (!F.gender || v.gender === F.gender) && (!F.region || v.region === F.region) && (!q || fold(v.id + " " + describe(v)).includes(q)));
    const groups = [["Yêu thích", hit.filter((v) => fav.includes(v.id))], ["Giọng của bạn", hit.filter((v) => v.custom && !fav.includes(v.id))],
      ["Tuyển chọn", hit.filter((v) => v.featured && !fav.includes(v.id))], ["Các giọng khác", hit.filter((v) => !v.custom && !v.featured && !fav.includes(v.id))]];
    list.replaceChildren(...groups.filter((g) => g[1].length).flatMap(([name, vs]) => [h("h3", { class: "group" }, name),
      h("div", { class: "voices" }, vs.map((v) => h("div", { class: "voice" + (v.id === selected() ? " sel" : "") },
        h("button", { class: "voice-main", "aria-pressed": String(v.id === selected()), onclick: () => { onpick(v.id); draw(); } }, avatar(v.id),
          h("span", { style: "min-width:0" }, h("b", { class: "ell" }, v.id), h("small", { class: "ell" }, describe(v)))),
        sampleBtn(v.id),
        iconBtn("star", fav.includes(v.id) ? "Bỏ yêu thích" : "Yêu thích", () => { toggleFav(v.id); draw(); }, { class: fav.includes(v.id) ? "on" : "" }),
        v.custom && !inDialog && iconBtn("trash", "Xoá giọng " + v.id, () => removeVoice(v.id)))))]));
    if (!hit.length) list.replaceChildren(h("div", { class: "empty" }, icon("search"), h("b", {}, "Không có giọng phù hợp"), "Thử bỏ bớt bộ lọc hoặc tìm tên khác."));
  };
  const bar = h("div", { class: "filters", style: inDialog ? "padding:0 0 16px" : null },
    h("div", { class: "search" }, icon("search"), h("input", { class: "field", type: "search", placeholder: "Tìm giọng", "aria-label": "Tìm giọng", value: F.q, oninput: (e) => { F.q = e.target.value; draw(); } })),
    chips("gender", "Nam và nữ", ["Nam", "Nữ"]), chips("region", "Mọi miền", ["Bắc", "Trung", "Nam"]));
  draw();
  return [bar, list];
}
function chooseVoice(current, onpick) {
  const [bar, list] = voiceBrowser(() => current, (id) => { onpick(id); closeModal(); }, true);
  openModal("Chọn giọng đọc", [bar, list]);
  list.querySelector(".sel")?.scrollIntoView({ block: "center" });
}
const removeVoice = (id) => confirmBox("Xoá giọng " + id + "?", "Giọng này sẽ mất hẳn. Các file đã tạo vẫn còn.", "Xoá giọng", guard(async () => {
  const r = await post("voices/delete", { id });
  S.voices = r.voices; S.settings = r.settings;
  render();
}));

/* ---------- hộp thoại ---------- */
const modal = $("modal");
let onModalClose = null;
function openModal(title, body, foot, cls = "") {
  modal.className = cls;
  modal.replaceChildren(h("div", { class: "dlg-head" }, h("h2", { id: "dlg-title" }, title), iconBtn("x", "Đóng", closeModal)),
    h("div", { class: "dlg-body" }, body), foot ? h("div", { class: "dlg-foot" }, foot) : "");
  modal.setAttribute("aria-labelledby", "dlg-title");
  if (!modal.open) modal.showModal();
}
const closeModal = () => modal.close();
modal.addEventListener("close", () => { sample.pause(); onModalClose?.(); onModalClose = null; modal.replaceChildren(); });
modal.addEventListener("mousedown", (e) => { if (e.target === modal) closeModal(); });
function confirmBox(title, text, label, run) {
  openModal(title, h("p", {}, text), [btn("Giữ lại", closeModal), btn(label, () => { closeModal(); run(); }, "danger")], "small");
}

/* ---------- thêm giọng riêng ---------- */
function cloneDialog() {
  let blob = null, rec = null, stream = null, timer = null, busy = false;
  const err = h("p", { class: "err", hidden: true, role: "alert" });
  const say = (m) => { err.textContent = m || ""; err.hidden = !m; };
  const status = h("p", {}, "Chọn một file hoặc thu trực tiếp. Đoạn 3–8 giây, một người nói, ít tiếng ồn cho kết quả tốt nhất.");
  const player = h("audio", { controls: true, hidden: true, style: "width:100%;margin-top:12px" });
  const well = h("div", { class: "well" });
  const name = h("input", { class: "field", id: "c-name", maxLength: 40, placeholder: "Ví dụ: Giọng của tôi" });
  const gender = h("select", { class: "field", id: "c-gender" }, h("option", { value: "" }, "Không ghi"), h("option", {}, "Nam"), h("option", {}, "Nữ"));
  const clean = h("input", { type: "checkbox", checked: true }), consent = h("input", { type: "checkbox", onchange: () => check() });
  const go = btn("Thêm giọng", () => submit(), "primary");
  const check = () => { go.disabled = busy || !blob || !name.value.trim() || !consent.checked; };
  name.addEventListener("input", check);
  const use = (b, label) => { blob = b; player.src = URL.createObjectURL(b); player.hidden = false; status.textContent = label; say(); check(); };
  const stopRec = () => { clearInterval(timer); if (rec?.state === "recording") rec.stop(); stream?.getTracks().forEach((t) => t.stop()); };
  const recBtn = btn("Thu âm", async () => {
    if (rec?.state === "recording") return stopRec();
    try { stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: false, noiseSuppression: false } }); }
    catch { return say("Không dùng được micro. Kiểm tra micro và quyền truy cập trong Cài đặt Windows, hoặc chọn file có sẵn."); }
    const parts = []; let sec = 0;
    rec = new MediaRecorder(stream);
    rec.ondataavailable = (e) => parts.push(e.data);
    rec.onstop = () => { well.classList.remove("rec"); recBtn.lastChild.textContent = "Thu lại"; use(new Blob(parts, { type: rec.mimeType }), `Đã thu ${sec} giây. Nghe lại trước khi thêm.`); };
    rec.start(); well.classList.add("rec"); recBtn.lastChild.textContent = "Dừng thu"; player.hidden = true; blob = null; check();
    const tick = () => { status.textContent = `Đang thu ${sec} giây. Đọc thử: “Hôm nay trời đẹp quá, mình muốn ra ngoài đi dạo một vòng rồi ghé quán cà phê quen.”`; };
    tick();
    timer = setInterval(() => { sec++; tick(); if (sec >= S.limits.clone_best + 4) stopRec(); }, 1000);
  }, "", "voice");
  const pickBtn = btn("Chọn file", () => { $("pick-audio").onchange = (e) => { const f = e.target.files[0]; e.target.value = ""; if (f) use(f, f.name); }; $("pick-audio").click(); }, "", "file");
  well.append(status, h("div", { class: "row" }, recBtn, pickBtn), player);
  const submit = async () => {
    busy = true; check(); say(); go.lastChild.textContent = "Đang xử lý, chờ chút…";
    try {
      const r = await api("voices/clone", { file: blob, query: { name: name.value, gender: gender.value, denoise: clean.checked ? 1 : 0 } });
      S.voices = r.voices; closeModal(); render();
      toast(`Đã thêm giọng ${r.name}.`, { action: "Nghe thử", run: () => playSample(r.name) });
    } catch (e) { say(e.message); }
    busy = false; go.lastChild.textContent = "Thêm giọng"; check();
  };
  onModalClose = () => { stopRec(); player.pause(); };
  check();
  openModal("Thêm giọng của bạn", h("div", { class: "form" }, well,
    h("div", { class: "row", style: "align-items:flex-start" }, h("div", { class: "grow" }, h("label", { class: "t", for: "c-name" }, "Tên giọng"), name),
      h("div", { style: "width:130px" }, h("label", { class: "t", for: "c-gender" }, "Giới tính"), gender)),
    h("label", { class: "tick" }, clean, h("span", {}, "Lọc tiếng ồn nền")),
    h("label", { class: "tick" }, consent, h("span", {}, "Đây là giọng của tôi, hoặc chủ giọng đã đồng ý cho tôi dùng.")), err),
    [btn("Huỷ", closeModal), go], "small");
}

/* ---------- soạn thảo ---------- */
const MODES = {
  text: { title: "Đọc văn bản", sub: "Mỗi dòng là một đoạn, giữa các đoạn có khoảng nghỉ.", hint: "Dán hoặc gõ văn bản vào đây, hoặc thả file vào cửa sổ." },
  dialogue: { title: "Hội thoại", sub: "Viết tên người nói, dấu hai chấm, rồi lời thoại. Mỗi người một giọng.", hint: "Lan: Chào Minh, cuối tuần này bạn có rảnh không?\nMinh: Mình rảnh chiều thứ bảy. Đi cà phê nhé?\nLan: Hay quá [cười], hẹn bạn ba giờ." },
  srt: { title: "Phụ đề thành giọng nói", sub: "Mở file .srt hoặc .vtt, giọng đọc sẽ khớp theo mốc thời gian.", hint: "1\n00:00:01,000 --> 00:00:03,500\nXin chào các bạn.\n\n2\n00:00:04,000 --> 00:00:07,000\nHôm nay mình sẽ kể một câu chuyện." },
};
const saveDraft = debounce(guard((mode, text) => post("draft", { mode, text })), 600);
const setText = (mode, text) => { S.drafts[mode] = text; saveDraft(mode, text); };
async function parseNow(mode) {
  try { S.parsed[mode] = await post("parse", { mode, text: S.drafts[mode] || "" }); }
  catch (e) { S.parsed[mode] = { error: e.message, count: 0, speakers: [] }; }
  if (S.view === mode) { drawStats(); if (mode === "dialogue") drawSide(); }
}
const parse = debounce(parseNow, 300);
/* người nói chưa được chọn giọng thì nhận một giọng tuyển chọn chưa ai dùng */
function cast() {
  const who = S.parsed.dialogue?.speakers || [], chosen = S.settings.speakers, out = {};
  for (const w of who) if (w.name && voice(chosen[w.name])) out[w.name] = chosen[w.name];
  const used = new Set(Object.values(out)), free = [S.settings.voice, ...S.voices.filter((v) => v.featured).map((v) => v.id)].filter((id, i, a) => a.indexOf(id) === i && !used.has(id));
  for (const w of who) if (w.name && !out[w.name]) out[w.name] = free.shift() || S.settings.voice;
  return out;
}

function composer(mode) {
  const M = MODES[mode];
  const area = h("textarea", { id: "area", class: mode === "text" ? "" : "mono", placeholder: M.hint, spellcheck: "false", "aria-label": M.title,
    oninput: (e) => { setText(mode, e.target.value); drawStats(); if (mode !== "text") parse(mode); } });
  area.value = S.drafts[mode] || "";
  const insert = (t) => { area.focus(); area.setRangeText(t, area.selectionStart, area.selectionEnd, "end"); area.dispatchEvent(new Event("input")); };
  const cues = h("div", { class: "menu-pop", hidden: true }, ["cười", "thở dài", "hắng giọng"].map((c) => h("button", { onclick: () => { cues.hidden = true; insert(`[${c}] `); } }, c[0].toUpperCase() + c.slice(1))),
    h("p", { class: "hint" }, "Chèn vào chỗ con trỏ. Tính năng thử nghiệm của mô hình."));
  const clear = () => { const old = area.value; if (!old) return; area.value = ""; area.dispatchEvent(new Event("input"));
    toast("Đã xoá văn bản.", { action: "Hoàn tác", run: () => { setText(mode, old); if (S.view === mode) { area.value = old; area.dispatchEvent(new Event("input")); } } }); };
  if (mode !== "text") parse(mode);
  return [
    h("div", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, M.title), h("p", {}, M.sub))),
    h("div", { class: "editor" }, h("div", { class: "tools" }, btn("Mở file", openFiles, "ghost", "file", { title: "Mở file (Ctrl+O)" }),
      mode !== "srt" && h("div", { class: "menu" }, btn("Cảm xúc", (e) => { e.stopPropagation(); cues.hidden = !cues.hidden; }, "ghost", "smile"), cues),
      h("span", { class: "gap" }), btn("Xoá hết", clear, "ghost", "trash")), area),
    h("div", { class: "stats", id: "stats" }),
  ];
}
document.addEventListener("click", () => document.querySelectorAll(".menu-pop").forEach((m) => { m.hidden = true; }));

function drawStats() {
  const el = $("stats"), mode = S.view;
  if (!el) return;
  const text = S.drafts[mode] || "", p = S.parsed[mode] || {};
  const stat = (v, label) => h("span", {}, h("b", { class: "num" }, v), " " + label);
  const out = [];
  if (mode === "srt" && text.trim()) {
    if (p.error || p.count === 0) out.push(h("span", { class: "bad" }, p.error || "Chưa thấy câu phụ đề nào. Cần có dòng thời gian dạng 00:00:01,000 --> 00:00:03,500."));
    else if (p.count) out.push(stat(count(p.count), "câu"), stat(clock(p.end), "tổng thời lượng"));
  } else {
    out.push(stat(count(text.length), "ký tự"));
    if (mode === "dialogue" && p.count) out.push(stat(count(p.count), "lượt lời"));
  }
  const spoken = mode === "srt" ? (p.count ? text.replace(/^[\d:,.\s>-]+$/gm, "").length : 0) : text.trim().length;
  if (spoken) {
    const sec = spoken / S.limits.chars_per_second / S.settings.speed;
    if (mode !== "srt") out.push(h("span", {}, "Khoảng ", h("b", {}, span(sec)), " audio"));
    out.push(h("span", {}, "Xử lý khoảng ", h("b", {}, span(spoken / S.limits.chars_per_second * S.settings.rtf))));
  }
  el.replaceChildren(...out);
  const go = $("go");
  if (go) go.disabled = !text.trim() || (mode === "srt" && !p.count);
}

const openFiles = () => $("pick-doc").click();
$("pick-doc").addEventListener("change", (e) => { const f = [...e.target.files]; e.target.value = ""; importFiles(f); });
async function importFiles(files) {
  const docs = [];
  for (const f of files) {
    try { docs.push({ name: f.name, ...(await api("import", { file: f, query: { name: f.name } })) }); }
    catch (e) { toast(e.message, { bad: true }); }
  }
  if (!docs.length) return;
  if (docs.length > 1) return batchDialog(docs);
  const d = docs[0], mode = d.kind === "srt" ? "srt" : S.view === "dialogue" ? "dialogue" : "text";
  const old = S.drafts[mode];
  setText(mode, d.text);
  go(mode);
  toast(`Đã mở ${d.name}.`, old?.trim() ? { action: "Hoàn tác", run: () => { setText(mode, old); go(mode); } } : {});
}
function batchDialog(docs) {
  const v = voice(S.settings.voice);
  const run = guard(async () => {
    closeModal();
    for (const d of docs) await post("jobs", { mode: d.kind === "srt" ? "srt" : "text", text: d.text, title: d.name.replace(/\.[^.]+$/, "") });
    await poll();
    toast(`Đã thêm ${docs.length} file vào hàng đợi.`);
  });
  openModal(`Đọc ${docs.length} file`, [h("p", { style: "margin-bottom:12px" }, `Mỗi file thành một bản đọc riêng, dùng giọng ${v?.id || S.settings.voice} và các tùy chọn hiện tại.`),
    docs.map((d) => h("div", { class: "opt" }, icon(d.kind === "srt" ? "cc" : "file"), h("span", { class: "ell" }, d.name), h("small", {}, count(d.text.length) + " ký tự")))],
    [btn("Huỷ", closeModal), btn("Thêm vào hàng đợi", run, "primary")], "small");
}

/* ---------- bảng tùy chọn ---------- */
function slider(label, key, min, max, step, show) {
  const val = h("span", { class: "num" }, show(S.settings[key]));
  const input = h("input", { type: "range", min: String(min), max: String(max), step: String(step), id: "s-" + key, oninput: (e) => {
    const v = +e.target.value; val.textContent = show(v); fill(); later({ [key]: v }); drawStats();
  } });
  const fill = () => input.style.setProperty("--fill", ((input.value - min) / (max - min) * 100) + "%");
  input.value = S.settings[key]; fill();
  return h("div", { class: "slider" }, h("label", { for: "s-" + key }, label, val), input);
}
function toggle(key, label, note, after) {
  const b = h("button", { class: "switch", role: "switch", "aria-checked": String(!!S.settings[key]), "aria-label": label, onclick: async () => {
    const v = !S.settings[key]; b.setAttribute("aria-checked", String(v)); await saveSettings({ [key]: v }); after?.();
  } });
  return h("div", { class: "opt" }, h("span", {}, label, note && h("small", {}, note)), b);
}
function segment(key, items, after) {
  return h("div", { class: "seg", role: "group" }, items.map(([v, label]) => h("button", { "aria-pressed": String(S.settings[key] === v), onclick: async (e) => {
    for (const b of e.currentTarget.parentNode.children) b.setAttribute("aria-pressed", String(b === e.currentTarget));
    await saveSettings({ [key]: v }); after?.();
  } }, label)));
}
const vi = (n, d = 2) => n.toFixed(d).replace(".", ",");
function voicePick(id, onpick, title) {
  return h("div", { class: "pick" }, h("button", { class: "pick-main", title: "Đổi giọng", onclick: () => chooseVoice(id, onpick) }, avatar(id, !!title),
    h("span", { style: "min-width:0;flex:1" }, h("b", { class: "ell" }, title || id), h("small", { class: "ell" }, title ? id : describe(voice(id))))), sampleBtn(id));
}
function drawSide() {
  const el = $("side"), mode = S.view;
  if (!MODES[mode]) return;
  const keep = el.querySelector(".side-body")?.scrollTop || 0, s = S.settings;
  const blocks = [];
  const pickMain = (id) => { saveSettings({ voice: id }).then(drawSide); };
  if (mode === "dialogue") {
    const who = (S.parsed.dialogue?.speakers || []), roles = cast();
    blocks.push(h("div", { class: "block" }, h("h2", {}, "Giọng từng người"),
      who.length ? who.map((w) => voicePick(roles[w.name] || s.voice, (id) => w.name ? saveSettings({ speakers: { ...S.settings.speakers, ...roles, [w.name]: id } }).then(drawSide) : pickMain(id), w.name || "Lời dẫn"))
        : h("p", { class: "hint" }, "Viết lời thoại, người nói sẽ hiện ở đây để bạn chọn giọng.")));
  } else blocks.push(h("div", { class: "block" }, h("h2", {}, "Giọng đọc"), voicePick(s.voice, pickMain)));
  blocks.push(h("div", { class: "block" }, slider("Tốc độ", "speed", 0.7, 1.5, 0.05, (v) => vi(v) + "×"),
    slider("Biểu cảm", "temperature", 0.3, 0.9, 0.05, (v) => v < 0.5 ? "Ổn định" : v > 0.7 ? "Giàu cảm xúc" : "Cân bằng"),
    mode !== "srt" && slider("Nghỉ giữa các đoạn", "gap", 0, 2, 0.1, (v) => vi(v, 1) + " giây")));
  if (mode === "srt") blocks.push(h("div", { class: "block" }, h("h2", {}, "Khớp thời gian"),
    toggle("srt_keep_timing", "Theo mốc phụ đề", "Tắt đi thì đọc nối tiếp nhau", drawSide),
    s.srt_keep_timing && toggle("srt_fit", "Tự đọc nhanh khi câu dài", "Tránh lấn sang câu sau")));
  const music = h("select", { class: "field", "aria-label": "Nhạc nền", onchange: (e) => { if (e.target.value === "+") { e.target.value = s.music; addMusic(); } else saveSettings({ music: e.target.value }).then(drawSide); } },
    h("option", { value: "" }, "Không có nhạc"), S.music.map((m) => h("option", { value: m }, m.replace(/\.[^.]+$/, ""))), h("option", { value: "+" }, "Thêm file nhạc…"));
  music.value = s.music;
  blocks.push(h("div", { class: "block" }, h("h2", {}, "Nhạc nền"), h("div", { class: "row", style: "gap:6px" }, music,
    s.music && iconBtn("trash", "Xoá file nhạc này", guard(async () => { const r = await post("music/delete", { name: s.music }); S.music = r.music; S.settings = r.settings; drawSide(); }))),
    s.music && slider("Âm lượng nhạc", "music_volume", 0.02, 0.6, 0.01, (v) => Math.round(v * 100) + "%"),
    s.music && h("p", { class: "hint" }, "Nhạc tự nhỏ lại khi có tiếng đọc.")));
  blocks.push(h("div", { class: "block" }, h("h2", {}, "File xuất ra"), segment("format", [["mp3", "MP3"], ["m4a", "M4A"], ["wav", "WAV"]]),
    h("div", { style: "margin-top:8px" }, toggle("captions", "Kèm phụ đề .srt"))));
  const start = btn("Tạo giọng nói", create, "primary", "wave", { id: "go", title: "Ctrl+Enter" });
  el.replaceChildren(h("div", { class: "side-body" }, blocks), h("div", { class: "side-foot" }, start));
  el.firstChild.scrollTop = keep;
  drawStats();
}
function addMusic() {
  $("pick-audio").onchange = guard(async (e) => {
    const f = e.target.files[0]; e.target.value = "";
    if (!f) return;
    const r = await api("music/add", { file: f, query: { name: f.name } });
    S.music = r.music; S.settings = r.settings; drawSide();
  });
  $("pick-audio").click();
}
const create = guard(async () => {
  const mode = S.view;
  if (!MODES[mode] || $("go")?.disabled) return;
  if (Object.keys(pending).length) { const p = pending; pending = {}; await saveSettings(p); }
  const waiting = S.jobs.some((j) => j.status === "running");
  if (mode === "dialogue") await parseNow(mode);
  await post("jobs", { mode, text: S.drafts[mode], options: mode === "dialogue" ? { speakers: cast() } : {} });
  await poll();
  if (waiting) toast("Đã thêm vào hàng đợi, sẽ đọc sau bản hiện tại.");
});

/* ---------- lịch sử ---------- */
function historyView() {
  const list = h("div");
  const draw = () => {
    const q = fold(S.historyQ), hit = S.history.filter((x) => !q || fold(x.title + " " + x.excerpt + " " + x.voices.join(" ")).includes(q));
    list.replaceChildren(...hit.slice(0, S.historyMax).map(historyRow));
    if (hit.length > S.historyMax) list.append(h("div", { class: "empty" }, btn("Xem thêm", () => { S.historyMax += 60; draw(); })));
    if (!hit.length) list.append(h("div", { class: "empty" }, icon("clock"), h("b", {}, q ? "Không tìm thấy" : "Chưa có bản đọc nào"),
      q ? "Thử từ khoá khác." : "Các file bạn tạo sẽ nằm ở đây để nghe lại hoặc sửa tiếp.", h("br"), !q && btn("Đọc văn bản đầu tiên", () => go("text"), "primary")));
    requestAnimationFrame(() => list.querySelectorAll("canvas").forEach((c) => wave(c, c.peaks, 0)));
  };
  setTimeout(draw);
  return [h("div", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Lịch sử"), h("p", { class: "ell" }, "Lưu tại " + S.settings.out_dir)),
    h("div", { class: "search", style: "width:230px" }, icon("search"), h("input", { class: "field", type: "search", placeholder: "Tìm bản đọc", "aria-label": "Tìm bản đọc", value: S.historyQ, oninput: (e) => { S.historyQ = e.target.value; draw(); } })),
    btn("Mở thư mục", guard(() => post("open-folder")), "", "folder")), h("div", { class: "scroll" }, list)];
}
function historyRow(x) {
  const when = new Date(x.created * 1000), today = new Date().toDateString() === when.toDateString();
  const date = today ? "Hôm nay " + when.toLocaleTimeString("vi-VN", { hour: "2-digit", minute: "2-digit" }) : when.toLocaleDateString("vi-VN");
  const c = h("canvas", { "aria-hidden": "true" }); c.peaks = x.peaks;
  const playing = S.now?.id === x.id && !audio.paused;
  return h("div", { class: "item" + (x.missing ? " missing" : "") + (S.now?.id === x.id ? " now" : ""), "data-id": x.id },
    iconBtn(playing ? "pause" : "play", "Phát " + x.title, () => S.now?.id === x.id ? playPause() : load(x, true), { class: "play", disabled: x.missing }),
    h("div", { class: "grow", style: "flex:1;min-width:0" }, h("b", { class: "ell" }, x.title),
      h("span", { class: "hint" }, x.missing ? "File đã bị xoá hoặc chuyển đi chỗ khác" : [clock(x.seconds), x.voices.slice(0, 3).join(", "), x.path.split(".").pop().toUpperCase() + (x.srt ? " + SRT" : ""), date].join("  ·  "))),
    c, iconBtn("reuse", "Sửa lại văn bản này", guard(() => reuse(x))), iconBtn("folder", "Mở nơi lưu file", guard(() => post("history/reveal", { id: x.id })), { disabled: x.missing }),
    iconBtn("trash", "Xoá", () => removeItem(x)));
}
async function reuse(x) {
  const r = await api("history/text", { query: { id: x.id } }), old = S.drafts[r.mode];
  setText(r.mode, r.text);
  await saveSettings(r.options);
  go(r.mode);
  if (old?.trim() && old !== r.text) toast("Đã mở lại văn bản cũ.", { action: "Hoàn tác", run: () => { setText(r.mode, old); go(r.mode); } });
}
const removeItem = (x) => {
  const files = h("input", { type: "checkbox", checked: !x.missing });
  openModal("Xoá bản đọc này?", h("div", { class: "form" }, h("p", {}, x.title), !x.missing && h("label", { class: "tick" }, files, h("span", {}, "Chuyển cả file âm thanh vào Thùng rác"))),
    [btn("Giữ lại", closeModal), btn("Xoá", guard(async () => {
      closeModal();
      if (S.now?.id === x.id) { audio.removeAttribute("src"); audio.load(); S.now = null; drawPlayer(); }   // nhả file để Windows cho xoá
      S.history = (await post("history/delete", { id: x.id, files: !x.missing && files.checked })).history;
      if (S.view === "history") render();
    }), "danger")], "small");
};

/* ---------- từ điển đọc ---------- */
function dictView() {
  const rows = S.settings.dictionary.map((x) => ({ ...x })), list = h("div");
  const save = debounce(() => saveSettings({ dictionary: rows.filter((r) => r.from.trim() || r.to.trim()) }), 400);
  const draw = (focus) => {
    list.replaceChildren(...rows.map((r, i) => h("div", { class: "dict" },
      h("input", { class: "field", value: r.from, placeholder: "BTC", "aria-label": "Chữ viết", oninput: (e) => { r.from = e.target.value; save(); } }), icon("chev"),
      h("input", { class: "field", value: r.to, placeholder: "ban tổ chức", "aria-label": "Đọc là", oninput: (e) => { r.to = e.target.value; save(); } }),
      iconBtn("trash", "Xoá dòng này", () => { rows.splice(i, 1); save(); draw(); }))));
    if (!rows.length) list.append(h("div", { class: "empty" }, icon("book"), h("b", {}, "Chưa có từ nào"), "Thêm chữ viết tắt hoặc tên riêng mà giọng đọc hay đọc sai."));
    if (focus) list.lastChild.querySelector("input").focus();
  };
  draw();
  return [h("div", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Từ điển đọc"), h("p", {}, "Chọn cách đọc cho chữ viết tắt, tên riêng. Áp dụng cho mọi bản đọc mới.")),
    btn("Thêm từ", () => { rows.push({ from: "", to: "" }); draw(true); }, "primary", "plus")),
    h("div", { class: "scroll" }, rows.length ? h("div", { class: "dict dict-head" }, h("span", {}, "Khi thấy chữ"), h("span"), h("span", {}, "Đọc là"), h("span")) : null, list,
      h("p", { class: "hint", style: "max-width:760px;margin-top:16px" }, "Phân biệt chữ hoa, chữ thường và chỉ khớp nguyên chữ: “BTC” không ảnh hưởng tới “TT-BTC”."))];
}

/* ---------- cập nhật ---------- */
/* Nội dung bản mới viết bằng Markdown trên GitHub: chỉ dựng tiêu đề, gạch đầu dòng, chữ đậm; còn lại là chữ thường. */
function richText(text) {
  const inline = (s) => s.replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1").split(/(\*\*[^*]+\*\*|`[^`]+`)/).map((p) =>
    p.startsWith("**") && p.length > 4 ? h("b", {}, p.slice(2, -2)) : p.startsWith("`") && p.length > 2 ? h("code", {}, p.slice(1, -1)) : p);
  const out = [];
  for (const raw of text.replace(/<!--[^]*?-->/g, "").split(/\r?\n/)) {
    const line = raw.trim(), head = line.match(/^#{1,6}\s+(.*)/), item = line.match(/^[-*+]\s+(.*)/);
    if (!line) continue;
    if (item) { if (out.at(-1)?.tagName !== "UL") out.push(h("ul")); out.at(-1).append(h("li", {}, inline(item[1]))); }
    else out.push(head ? h("h4", {}, inline(head[1])) : h("p", {}, inline(line)));
  }
  return out;
}
const newVersion = () => ["available", "downloading", "installing"].includes(S.update.status);
function drawUpdate() {
  const el = $("update"), u = S.update;
  if (!el) return;
  const kept = el.querySelector(".notes")?.scrollTop || 0, busy = u.status === "downloading" || u.status === "installing";
  const mb = (x) => count(Math.round(x)) + " MB";
  const [title, note] = {
    checking: ["Đang kiểm tra…", `Bản đang dùng: ${S.version}`],
    latest: ["Bạn đang dùng bản mới nhất", `Phiên bản ${S.version}`],
    available: [`Đã có bản ${u.version}`, `Bản đang dùng: ${S.version}` + (u.direct ? `. Tải khoảng ${mb(u.size_mb)}, giọng và lịch sử được giữ nguyên.` : "")],
    downloading: [`Đang tải bản ${u.version}`, `${mb(u.size_mb * u.progress)} / ${mb(u.size_mb)}`],
    installing: ["Đang mở bộ cài", "Windows có thể hỏi quyền cài đặt. Ứng dụng sẽ tự đóng rồi mở lại."],
  }[u.status] || [`Phiên bản ${S.version}`, "Chưa kiểm tra bản mới"];
  const run = (path) => guard(async () => { S.update = (await post(path)).update; onUpdate(); poll(); });
  el.replaceChildren(
    h("div", { class: "line" }, h("div", { role: "status" }, h("b", {}, title), h("span", { class: "hint" }, note)),
      newVersion() ? (u.direct ? btn("Cập nhật ngay", run("update/install"), "primary", null, { disabled: busy }) : btn("Mở trang tải", guard(() => post("update/page")), "primary"))
        : btn("Kiểm tra bản mới", run("update/check"), "", "reuse", { disabled: u.status === "checking" })),
    ...[u.status === "downloading" && h("progress", { max: "1", value: String(u.progress), "aria-label": "Tiến độ tải" }),
      u.error && h("p", { class: "update-error", role: "alert" }, u.error),
      newVersion() && u.notes?.length && h("div", { class: "notes", tabIndex: 0, "aria-label": "Có gì mới" }, u.notes.map((n) => [
        h("h3", {}, `Có gì mới trong ${n.version}`, n.date && h("span", { class: "hint" }, n.date.split("-").reverse().join("/"))),
        n.text.trim() ? richText(n.text) : h("p", { class: "hint" }, "Bản này không có ghi chú.")]))].filter(Boolean));
  const box = el.querySelector(".notes");
  if (box) box.scrollTop = kept;
}
let told = "", drawnUpdate = "";
function onUpdate() {
  const now = JSON.stringify(S.update);
  if (now === drawnUpdate) return;
  drawnUpdate = now;
  $("nav").querySelector("[data-view=settings]")?.classList.toggle("dot", newVersion());
  drawUpdate();
  if (S.update.status === "available" && told !== S.update.version) {
    told = S.update.version;
    if (S.view !== "settings") toast(`Đã có VieSay ${told}.`, { action: "Xem", run: () => go("settings") });
  }
}

/* ---------- cài đặt ---------- */
function settingsView() {
  const s = S.settings;
  const line = (title, note, ctl) => h("div", { class: "line" }, h("div", {}, h("b", {}, title), note && h("span", { class: "hint" }, note)), ctl);
  const sw = (key, title, note) => line(title, note, toggle(key, title).lastChild);
  const bit = h("select", { class: "field", style: "width:130px", "aria-label": "Chất lượng file", onchange: (e) => saveSettings({ bitrate: +e.target.value }) }, [128, 192, 256, 320].map((b) => h("option", { value: String(b) }, b + " kbps")));
  bit.value = String(s.bitrate);
  const model = (v, title, note) => h("button", { class: "card", "aria-pressed": String(s.precision === v), onclick: guard(async () => {
    if (S.settings.precision === v) return;
    S.settings = (await post("settings", { precision: v })).settings; await poll(); render();
  }) }, h("b", {}, title), h("span", { class: "hint" }, note));
  return [h("div", { class: "head" }, h("h1", {}, "Cài đặt")), h("div", { class: "scroll" }, h("div", { class: "set" },
    h("section", {}, h("h2", {}, "Cập nhật"), h("div", { id: "update" }),
      sw("auto_update", "Tự kiểm tra khi mở ứng dụng", "Chỉ hỏi GitHub xem có bản mới, không gửi văn bản hay giọng của bạn")),
    h("section", {}, h("h2", {}, "Giao diện"), line("Màu nền", null, segment("theme", [["system", "Theo máy"], ["light", "Sáng"], ["dark", "Tối"]], applyTheme))),
    h("section", {}, h("h2", {}, "File xuất ra"),
      line("Thư mục lưu", s.out_dir, btn("Đổi thư mục", guard(async () => { S.settings = (await post("pick-folder")).settings; render(); }), "", "folder")),
      line("Chất lượng MP3, M4A", "Cao hơn thì file nặng hơn", bit),
      sw("normalize", "Cân bằng âm lượng", "Các file to nhỏ đều nhau, theo mức các nền tảng nghe nhạc hay dùng")),
    h("section", {}, h("h2", {}, "Mô hình giọng nói"), h("div", { class: "cards" },
      model("fp32", "Chất lượng cao", "Âm thanh tốt nhất, phù hợp đa số máy."),
      model("int8", "Nhanh", "Nhẹ và nhanh hơn. Cần CPU đời mới, máy cũ có thể bị méo tiếng. Lần đầu tải thêm khoảng 165 MB.")),
      h("div", { style: "margin-top:10px" }, sw("math_mode", "Đọc công thức toán", "Đọc phần nằm giữa hai dấu $, ví dụ $\\frac{1}{2}$"))),
    h("section", {}, h("h2", {}, "Trợ giúp"),
      line("Không nghe thấy tiếng?", "Kiểm tra Windows đang phát ra loa hay tai nghe nào", btn("Mở cài đặt âm thanh", guard(() => post("sound-settings")), "", "speaker")),
      line("Dữ liệu và nhật ký lỗi", "Lịch sử, giọng của bạn, log.txt", btn("Mở thư mục", guard(() => post("open-data")), "", "folder")),
      line("Phím tắt", "Ctrl+Enter tạo giọng nói, Ctrl+O mở file, phím cách phát hoặc dừng")),
    h("section", {}, h("p", { class: "hint" }, `${S.app} ${S.version}. Giọng nói do mô hình VieNeu-TTS của Phạm Nguyễn Ngọc Bảo tạo ra, chạy hoàn toàn trên máy bạn (giấy phép Apache 2.0).`))))];
}

/* ---------- thanh phát ---------- */
const audio = $("audio");
function load(x, play) {
  S.now = x; sample.pause();
  audio.src = media("audio", x.id);
  if (play) audio.play().catch(() => toast("Không phát được file này. File có thể đã bị xoá.", { bad: true }));
  drawPlayer(); markRows();
}
const playPause = () => { if (!S.now) return; if (audio.paused) { sample.pause(); audio.play().catch(() => {}); } else audio.pause(); };
const length = () => Number.isFinite(audio.duration) ? audio.duration : S.now?.seconds || 0;
const seek = (t) => { audio.currentTime = Math.min(Math.max(0, t), Math.max(0, length() - 0.05)); tick(); };
function drawPlayer() {
  const x = S.now, el = $("player");
  if (!x) return el.replaceChildren(h("span", { class: "idle" }, S.history.length ? "Chọn một bản trong Lịch sử để nghe lại." : "Bản đọc vừa tạo sẽ phát ở đây."));
  el.replaceChildren(
    h("button", { class: "big", id: "pp", onclick: playPause, "aria-label": "Phát hoặc tạm dừng" }, icon("play")),
    h("div", { class: "meta" }, h("b", { class: "ell", title: x.title }, x.title), h("span", { class: "hint ell", style: "display:block" }, x.voices.join(", "))),
    h("canvas", { id: "pw", tabIndex: 0, role: "slider", "aria-label": "Vị trí phát", "aria-valuemin": "0", onpointerdown: (e) => {
      const c = e.currentTarget, move = (ev) => seek((ev.clientX - c.getBoundingClientRect().left) / c.clientWidth * length());
      c.setPointerCapture(e.pointerId); move(e); c.onpointermove = move; c.onpointerup = c.onpointercancel = () => { c.onpointermove = null; };
    }, onkeydown: (e) => { const d = { ArrowRight: 5, ArrowLeft: -5 }[e.key]; if (d) { e.preventDefault(); seek(audio.currentTime + d); } } }),
    h("span", { class: "num hint", id: "pt", style: "min-width:92px;text-align:right" }),
    iconBtn("folder", "Mở nơi lưu file", guard(() => post("history/reveal", { id: x.id }))),
    iconBtn("speaker", "Không nghe thấy tiếng? Đổi loa", guard(() => post("sound-settings"))));
  tick();
}
function tick() {
  const c = $("pw");
  if (!c || !S.now) return;
  const len = length(), t = audio.currentTime || 0;
  wave(c, S.now.peaks, len ? t / len : 0);
  $("pt").textContent = clock(t) + " / " + clock(len);
  c.setAttribute("aria-valuemax", String(Math.round(len))); c.setAttribute("aria-valuenow", String(Math.round(t))); c.setAttribute("aria-valuetext", clock(t));
}
function markRows() {
  $("pp")?.querySelector("use").setAttribute("href", audio.paused ? "#i-play" : "#i-pause");
  for (const r of document.querySelectorAll(".item")) {
    const on = r.dataset.id === S.now?.id;
    r.classList.toggle("now", on);
    r.querySelector(".play use").setAttribute("href", on && !audio.paused ? "#i-pause" : "#i-play");
  }
}
let raf = 0;
const loop = () => { tick(); raf = audio.paused ? 0 : requestAnimationFrame(loop); };
for (const e of ["play", "pause", "ended", "loadedmetadata"]) audio.addEventListener(e, () => { markRows(); tick(); if (!raf && !audio.paused) loop(); });

/* ---------- việc đang chạy ---------- */
function drawJob() {
  const el = $("job"), live = S.jobs.filter((j) => j.status === "running" || j.status === "queued"), j = live[0];
  el.hidden = !j;
  if (!j) { el.replaceChildren(); el.dataset.id = ""; return; }
  if (el.dataset.id !== j.id) {
    el.dataset.id = j.id;
    el.replaceChildren(h("div", { class: "meta" }, h("b", { class: "ell" }, j.title), h("span", { class: "hint ell", id: "jm", style: "display:block" })),
      h("canvas", { id: "jw", role: "progressbar", "aria-label": "Tiến độ", "aria-valuemin": "0", "aria-valuemax": "100" }), h("span", { class: "pct num", id: "jp" }),
      btn("", queueDialog, "ghost", null, { id: "jq" }), btn("Dừng", guard(async () => { await post("jobs/cancel", { id: el.dataset.id }); poll(); }), "danger", "stop", { id: "js" }));
  }
  const pct = Math.floor(j.progress * 100);
  $("jm").textContent = j.message + (j.eta ? ", còn khoảng " + span(j.eta) : "");
  $("jp").textContent = pct + "%";
  $("js").disabled = j.message.startsWith("Đang dừng");
  $("jq").hidden = live.length < 2; $("jq").lastChild.textContent = `Còn ${live.length - 1} bản chờ`;
  const c = $("jw"), n = Math.max(1, Math.floor(c.clientWidth / 5)), filled = Math.round(n * j.progress);
  const src = j.peaks.length ? j.peaks : [0.15], bars = Array.from({ length: n }, (_, i) => i < filled ? src[Math.floor(i / Math.max(filled, 1) * src.length)] : 0);
  wave(c, bars, j.progress, "--warm", "--line");
  c.setAttribute("aria-valuenow", String(pct));
}
function queueDialog() {
  const live = S.jobs.filter((j) => j.status === "running" || j.status === "queued");
  openModal("Hàng đợi", live.map((j) => h("div", { class: "opt" }, h("span", { class: "ell" }, j.title, h("small", {}, j.message)),
    iconBtn("x", "Bỏ " + j.title, guard(async (e) => { const row = e.target.closest(".opt"); await post("jobs/cancel", { id: j.id }); row.remove(); poll(); })))), null, "small");
}
const seen = new Set();
async function onFinished(j) {
  if (j.status === "error") toast(j.message, { bad: true });
  if (j.status !== "done") return;
  S.history = (await api("history")).history;
  S.settings.rtf = S.settings.rtf || 1;
  const x = S.history.find((i) => i.id === j.history_id);
  if (x) {
    if (audio.paused) load(x, false);
    toast(x.notes.length ? `Đã tạo xong, ${x.notes.join("; ")}.` : "Đã tạo xong.", { action: "Nghe", run: () => load(x, true) });
  }
  if (S.view === "history") render();
}
let polling = null, timer = 0;
function poll() {
  return polling ??= (async () => {
    clearTimeout(timer);
    try {
      const r = await api("state"), was = JSON.stringify(S.engine);
      S.jobs = r.jobs; S.engine = r.engine; S.update = r.update; onUpdate();
      if (was !== JSON.stringify(S.engine)) drawEngine();
      drawJob();
      for (const j of S.jobs) if (!["queued", "running"].includes(j.status) && !seen.has(j.id)) { seen.add(j.id); await onFinished(j); }
    } catch (e) { if (S.engine.status !== "lost") { S.engine = { status: "lost" }; drawEngine(); } }
    polling = null;
    timer = setTimeout(poll, S.jobs.some((j) => j.status === "running") || ["checking", "downloading"].includes(S.update.status) ? 250 : 1200);
  })();
}
function drawEngine() {
  const e = S.engine, el = $("engine");
  const text = { ready: "Sẵn sàng, chạy trên máy bạn", loading: e.downloaded_mb > 1 ? `Đang tải mô hình, đã xong ${count(e.downloaded_mb)} MB` : "Đang khởi động mô hình…",
    error: "Chưa tải được mô hình. Lần đầu dùng cần có mạng.", lost: "Mất kết nối với phần xử lý. Hãy mở lại ứng dụng." }[e.status];
  el.className = e.status;
  el.title = e.error || text;
  el.replaceChildren(h("span", { class: "dot " + (e.status === "ready" ? "" : e.status === "loading" ? "loading" : "error") }),
    h("span", { class: "txt" }, text, e.status === "error" && h("br"), e.status === "error" && h("button", { onclick: guard(async () => { await post("retry-model"); poll(); }) }, "Thử lại")));
}

/* ---------- khung ---------- */
const NAV = [["Tạo mới"], ["text", "text", "Đọc văn bản"], ["dialogue", "chat", "Hội thoại"], ["srt", "cc", "Phụ đề"],
  ["Thư viện"], ["voices", "voice", "Giọng đọc"], ["dict", "book", "Từ điển đọc"], ["history", "clock", "Lịch sử"], ["Ứng dụng"], ["settings", "gear", "Cài đặt"]];
function go(view) { S.view = view; render(); $("main").focus({ preventScroll: true }); }
function render() {
  $("nav").replaceChildren(...NAV.map(([id, ic, label]) => ic ? h("button", { class: "nav-item" + (id === "settings" && newVersion() ? " dot" : ""), "data-view": id, title: label, "aria-label": label, "aria-current": S.view === id ? "page" : null, onclick: () => go(id) }, icon(ic), h("span", {}, label)) : h("div", { class: "nav-label" }, id)));
  const editing = !!MODES[S.view];
  $("app").classList.toggle("wide", !editing);
  const pages = { dict: dictView, history: historyView, settings: settingsView, voices: () => {
    const [bar, list] = voiceBrowser(() => S.settings.voice, (id) => saveSettings({ voice: id }));
    return [h("div", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Giọng đọc"), h("p", {}, `${S.voices.length} giọng. Bấm vào một giọng để dùng cho bản đọc mới.`)), btn("Thêm giọng của bạn", cloneDialog, "primary", "plus")), bar, h("div", { class: "scroll" }, list)];
  } };
  $("main").replaceChildren(...(editing ? composer(S.view) : pages[S.view]()));
  if (editing) drawSide(); else $("side").replaceChildren();
  drawUpdate();
}
const dark = matchMedia("(prefers-color-scheme: dark)");
function applyTheme() {
  const t = S.settings.theme;
  document.documentElement.dataset.theme = t === "system" ? (dark.matches ? "dark" : "light") : t;
  tick(); drawJob(); document.querySelectorAll(".item canvas").forEach((c) => wave(c, c.peaks, 0));
}
dark.addEventListener("change", applyTheme);
addEventListener("resize", debounce(() => { tick(); drawJob(); }, 80));

document.addEventListener("keydown", (e) => {
  if (modal.open) return;
  if (e.ctrlKey && e.key === "Enter") { e.preventDefault(); create(); }
  else if (e.ctrlKey && e.key.toLowerCase() === "o") { e.preventDefault(); openFiles(); }
  else if (e.key === " " && !e.target.closest("input,textarea,select,button")) { e.preventDefault(); playPause(); }
  else if (e.key === "Escape") document.querySelectorAll(".menu-pop").forEach((m) => { m.hidden = true; });
});
let drags = 0;
const hasFiles = (e) => [...(e.dataTransfer?.types || [])].includes("Files");
addEventListener("dragenter", (e) => { if (hasFiles(e) && !modal.open) { drags++; $("drop").hidden = false; } });
addEventListener("dragleave", (e) => { if (hasFiles(e) && --drags <= 0) { drags = 0; $("drop").hidden = true; } });
addEventListener("dragover", (e) => { if (hasFiles(e)) e.preventDefault(); });
addEventListener("drop", (e) => { if (!hasFiles(e)) return; e.preventDefault(); drags = 0; $("drop").hidden = true; if (!modal.open) importFiles([...e.dataTransfer.files]); });

(async () => {
  try {
    const b = await api("boot");
    Object.assign(S, { voices: b.voices, settings: b.settings, history: b.history, drafts: b.drafts, music: b.music, jobs: b.jobs, engine: b.engine, update: b.update, limits: b.limits, app: b.app, version: b.version });
    b.jobs.forEach((j) => { if (!["queued", "running"].includes(j.status)) seen.add(j.id); });
    applyTheme(); render(); drawEngine(); drawJob(); drawPlayer(); poll();
  } catch (e) { $("main").replaceChildren(h("div", { class: "empty" }, h("b", {}, "Không mở được giao diện"), e.message)); }
})();
