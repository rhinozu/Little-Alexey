"use strict";

const { invoke, Channel } = window.__TAURI__.core;
const $ = (selector) => document.querySelector(selector);

const form = $("#download-form");
const videoUrl = $("#video-url");
const urlError = $("#url-error");
const folderButton = $("#folder");
const folderName = $("#folder-name");
const folderError = $("#folder-error");
const formatSelect = $("#format");
const qualitySelect = $("#quality");
const captions = $("#captions");
const captionOptions = $("#caption-options");
const tasks = $("#tasks");
const empty = $("#empty");
const queueCount = $("#queue-count");
const clear = $("#clear");
const announcements = $("#announcements");
const downloadButton = $("#download");
const downloadLabel = $("#download-label");
const updateButton = $("#check-components");
const componentSummary = $("#component-summary");
const componentSummaryText = componentSummary.querySelector(".status-text");
const componentResults = $("#component-results");
const logError = $("#log-error");
const updateDialog = $("#update-dialog");
const updateMessage = $("#update-message");
const copyCaption = $("#copy-caption");
const toast = $("#toast");
const tooltip = $("#tooltip");

// ---------- Settings (kept between launches; a missing or blocked storage is not an error) ----------
const SETTINGS_KEY = "little-alexey.settings";
const settings = (() => {
  try {
    return JSON.parse(localStorage.getItem(SETTINGS_KEY)) || {};
  } catch {
    return {};
  }
})();
function saveSettings() {
  try {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings));
  } catch {
    // Settings are a convenience; the window works without them.
  }
}

// ---------- Sites and links ----------
const supportedSites = {
  YouTube: ["youtube.com", "youtu.be"],
  Instagram: ["instagram.com"],
  // Pinterest with its regional sites (ru.pinterest.com, pinterest.de, …), as the backend accepts them.
  Pinterest: ["pin.it", ...["com", "fr", "de", "ch", "jp", "cl", "ca", "it", "co.uk", "nz", "ru", "com.au", "at", "pt", "co.kr", "es", "com.mx", "dk", "ph", "th", "com.uy", "co", "nl", "info", "kr", "ie", "vn", "com.vn", "ec", "mx", "in", "pe", "co.at", "hu", "co.in", "co.nz", "id", "com.ec", "com.py", "tw", "be", "uk", "com.bo", "com.pe", "se", "pl"].map((tld) => "pinterest." + tld)],
  "VK Видео": ["vkvideo.ru", "vk.com", "vk.ru"],
};
const siteIcons = { YouTube: "youtube", Instagram: "instagram", Pinterest: "pinterest", "VK Видео": "vkvideo" };

function parseUrl(value) {
  try {
    const url = new URL(value);
    if (!["http:", "https:"].includes(url.protocol) || url.username || url.password || url.port) return null;
    return url;
  } catch {
    return null;
  }
}

function siteFor(value) {
  const url = parseUrl(value);
  if (!url) return null;
  return Object.keys(supportedSites).find((site) => supportedSites[site].some(
    (domain) => url.hostname === domain || url.hostname.endsWith("." + domain),
  )) || null;
}

/** "video", "playlist" or "videoInPlaylist"; the same rules as the backend. */
function linkKind(value) {
  const url = parseUrl(value);
  if (!url || siteFor(value) !== "YouTube") return "video";
  const list = url.searchParams.get("list");
  const video = url.searchParams.get("v") || (url.hostname === "youtu.be" && url.pathname.length > 1)
    || url.pathname.startsWith("/shorts/") || url.pathname.startsWith("/live/");
  if (list && video) return "videoInPlaylist";
  if (list) return "playlist";
  // A channel or its tab (/@name, /@name/videos, /channel/…, /c/…, /user/…): a list, not one video.
  const [first, second] = url.pathname.replace(/^\/+/, "").split("/");
  if (!video && ((first?.startsWith("@") && first.length > 1) || (["channel", "c", "user"].includes(first) && second))) return "playlist";
  return "video";
}

/** Instagram /p/ and /tv/ links (with or without the user name): possibly a carousel. Reels are single. */
function isInstagramCarouselLink(value) {
  const url = parseUrl(value);
  return siteFor(value) === "Instagram" && /^\/(?:[^/]+\/)?(p|tv)\/[^/]+/.test(url.pathname);
}

function isInstagramPost(value) {
  const url = parseUrl(value);
  return siteFor(value) === "Instagram" && /^\/(?:[^/]+\/)?(p|reel|reels|tv)\/[^/]+/.test(url.pathname);
}

// ---------- Formats and quality ----------
const formatInfo = {
  "video:mp4": { badge: "MP4", note: "H.264 и AAC, если есть" },
  "video:mkv": { badge: "MKV", note: "Любые кодеки без перекодирования" },
  "video:webm": { badge: "WebM", note: "VP9 или AV1 и Opus" },
  "video:mov": { badge: "MOV", note: "H.264 и AAC для монтажа" },
  "video:original": { badge: "ORIG", note: "Без перекодирования" },
  "audio:mp3": { badge: "MP3", note: "Перекодирование в MP3", lossy: true },
  "audio:m4a": { badge: "M4A", note: "AAC в контейнере M4A", lossy: true },
  "audio:wav": { badge: "WAV", note: "Без сжатия" },
  "audio:flac": { badge: "FLAC", note: "Сжатие без потерь" },
  "audio:opus": { badge: "OPUS", note: "Opus", lossy: true },
  "audio:ogg": { badge: "OGG", note: "Vorbis в контейнере Ogg", lossy: true },
  "audio:original": { badge: "AUDIO", note: "Original Audio: исходная дорожка без перекодирования" },
};
const videoQualities = [
  ["max", "Максимальное"],
  ["4320", "4320p — 8K UHD"],
  ["2160", "2160p — 4K UHD"],
  ["1440", "1440p — QHD"],
  ["1080", "1080p — Full HD"],
  ["720", "720p — HD"],
  ["480", "480p"],
  ["360", "360p"],
  ["240", "240p"],
  ["144", "144p"],
];
const audioQualities = [
  ["max", "Максимальное (VBR)"],
  ["320", "320 кбит/с"],
  ["256", "256 кбит/с"],
  ["192", "192 кбит/с"],
  ["128", "128 кбит/с"],
  ["96", "96 кбит/с"],
  ["64", "64 кбит/с"],
];

function selectedFormat() {
  const [mode, format] = formatSelect.value.split(":");
  return { mode, format, info: formatInfo[formatSelect.value] };
}

function fillQuality() {
  const { mode, format, info } = selectedFormat();
  qualitySelect.replaceChildren();
  let choices;
  let wanted;
  if (mode === "video") {
    choices = videoQualities;
    wanted = settings.videoQuality || "1080";
  } else if (info.lossy) {
    choices = audioQualities;
    wanted = (settings.audioQuality || {})[format] || "192";
  } else {
    choices = [["none", format === "original" ? "Как в источнике" : "Без потерь"]];
    wanted = "none";
  }
  for (const [value, label] of choices) qualitySelect.append(new Option(label, value, false, value === wanted));
  qualitySelect.disabled = choices.length === 1;
  $("#format-badge").textContent = info.badge;
  $("#format-note").textContent = info.note;
  $("#format-kind").dataset.icon = mode === "audio" ? "audio" : "video";
  downloadLabel.textContent = mode === "audio" ? "Скачать аудио" : "Скачать видео";
  syncBatchLabel();
  refreshSelects();
}

function refreshSelects() {
  for (const select of [formatSelect, qualitySelect, $("#language")]) select.wowRefresh?.();
}

formatSelect.addEventListener("change", () => {
  settings.format = formatSelect.value;
  saveSettings();
  fillQuality();
});
qualitySelect.addEventListener("change", () => {
  const { mode, format } = selectedFormat();
  if (mode === "video") settings.videoQuality = qualitySelect.value;
  else settings.audioQuality = { ...(settings.audioQuality || {}), [format]: qualitySelect.value };
  saveSettings();
});

function outputRequest() {
  const { mode, format, info } = selectedFormat();
  const value = qualitySelect.value;
  if (mode === "video") {
    return {
      kind: "video",
      container: format,
      quality: value === "max" ? null : Number(value),
      limit: settings.limit || "strict",
      hdr: Boolean(settings.hdr),
    };
  }
  return { kind: "audio", format, bitrate: info.lossy && value !== "max" ? Number(value) : null };
}

// ---------- Small helpers ----------
let saveFolder = "";
let processing = false;
let updating = false;
let checkingComponents = true;
let componentsReady = false;
const pending = [];

function showError(element, message = "") {
  element.textContent = message;
  element.hidden = !message;
}

function showUrlError(message = "", invalid = Boolean(message)) {
  showError(urlError, message);
  videoUrl.setAttribute("aria-invalid", String(invalid));
}

function setFolder(path) {
  saveFolder = path;
  folderName.textContent = path;
  folderButton.dataset.tip = path;
  showError(folderError);
  settings.folder = path;
  saveSettings();
}

let toastTimer = 0;
function showToast(message, kind = "info") {
  toast.textContent = message;
  toast.dataset.kind = kind;
  toast.hidden = false;
  placeToast();
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { toast.hidden = true; }, kind === "error" ? 5200 : 2400);
  announcements.textContent = message;
}

// A short notice never covers a button, field or other control (0.7.0, from the wow-v2 preview of
// Theme Builder). It starts at its usual place above the bottom edge and moves up in 4 px steps,
// then sideways, until nothing interactive is under it. Inside an open dialog only the dialog counts.
const interactiveSelector = "button, input, select, textarea, a[href], summary, [role=button], [role=menuitem], [role=menuitemradio], [role=checkbox], [tabindex]:not([tabindex='-1'])";
function placeToast() {
  if (toast.hidden) return;
  toast.style.bottom = "";
  toast.style.left = "";
  const scope = document.querySelector("dialog[open]") || document;
  const blockers = [...scope.querySelectorAll(interactiveSelector)]
    .filter((element) => !toast.contains(element) && element.getClientRects().length)
    .map((element) => element.getBoundingClientRect())
    .filter((rect) => rect.width > 0 && rect.height > 0);
  const base = parseFloat(getComputedStyle(toast).bottom) || 40;
  const width = toast.offsetWidth;
  const height = toast.offsetHeight;
  const margin = 6;
  const free = (left, bottom) => {
    const top = innerHeight - bottom - height;
    return blockers.every((rect) => left + width + margin <= rect.left || left - margin >= rect.right
      || top + height + margin <= rect.top || top - margin >= rect.bottom);
  };
  const centre = (innerWidth - width) / 2;
  const top = document.querySelector(".titlebar")?.getBoundingClientRect().bottom ?? 0;
  for (const shift of [0, -0.25, 0.25, -0.4, 0.4]) {
    const left = Math.min(Math.max(8, centre + shift * innerWidth), innerWidth - width - 8);
    for (let bottom = base; innerHeight - bottom - height >= top + 8; bottom += 4) {
      if (free(left, bottom)) {
        if (bottom !== base) toast.style.bottom = bottom + "px";
        if (shift) { toast.style.left = left + "px"; toast.style.transform = "none"; } else { toast.style.transform = ""; }
        return;
      }
    }
  }
  toast.style.transform = "";
}
addEventListener("resize", () => placeToast());

// ---------- Own title bar: minimise, maximise / restore, close ----------
const tauriWindow = window.__TAURI__?.window?.getCurrentWindow?.();
function syncMaximized() {
  if (!tauriWindow) return;
  tauriWindow.isMaximized().then((value) => {
    document.documentElement.dataset.maximized = String(value);
    const button = $("#window-maximize");
    const label = value ? "Восстановить" : "Развернуть";
    button.setAttribute("aria-label", label);
    button.dataset.tip = label;
  }).catch(() => {});
}
const windowActions = {
  "window-minimize": () => tauriWindow?.minimize().catch((error) => sendUiError(error)),
  "window-maximize": () => tauriWindow?.toggleMaximize().then(syncMaximized).catch((error) => sendUiError(error)),
  "window-close": () => tauriWindow?.close().catch((error) => sendUiError(error)),
};
for (const [id, action] of Object.entries(windowActions)) $("#" + id).addEventListener("click", action);
if (tauriWindow) {
  tauriWindow.onResized(() => syncMaximized()).catch(() => {});
  syncMaximized();
}
// A modal dialog makes the rest of the page inert, the title bar too. Its backdrop still receives
// the mouse: a press on the backdrop over the title bar does what the title bar would do there
// (button, double-click maximise, drag), so the window stays manageable with a dialog open.
document.addEventListener("mousedown", (event) => {
  const dialog = event.target;
  if (!tauriWindow || event.button !== 0 || !(dialog instanceof HTMLDialogElement) || !dialog.open) return;
  const box = dialog.getBoundingClientRect();
  const { clientX: x, clientY: y } = event;
  if (x >= box.left && x <= box.right && y >= box.top && y <= box.bottom) return;
  const bar = $("#titlebar").getBoundingClientRect();
  if (y < bar.top || y > bar.bottom) return;
  event.preventDefault();
  const button = [...document.querySelectorAll(".titlebar-button")].find((item) => {
    const rect = item.getBoundingClientRect();
    return x >= rect.left && x <= rect.right;
  });
  if (button) windowActions[button.id]();
  else if (event.detail === 2) tauriWindow.toggleMaximize().then(syncMaximized).catch((error) => sendUiError(error));
  else tauriWindow.startDragging?.().catch((error) => sendUiError(error));
});

function syncCaptions() {
  captionOptions.hidden = !captions.checked;
  settings.captions = captions.checked;
  saveSettings();
}

function syncActions() {
  // An update does not stop downloads: a running video keeps its copies of the tools.
  updateButton.disabled = checkingComponents || updating;
  downloadButton.disabled = checkingComponents || !componentsReady;
}

function syncInstagram() {
  copyCaption.hidden = !isInstagramPost(videoUrl.value.trim());
}

// ---------- Tooltips ----------
let tipTarget = null;
function placeTooltip(target) {
  const text = target.dataset.tip;
  if (!text) return;
  tipTarget = target;
  tooltip.textContent = text;
  tooltip.hidden = false;
  const box = target.getBoundingClientRect();
  const tip = tooltip.getBoundingClientRect();
  let left = Math.min(Math.max(8, box.left + box.width / 2 - tip.width / 2), innerWidth - tip.width - 8);
  let top = box.bottom + 8;
  if (top + tip.height > innerHeight - 8) top = box.top - tip.height - 8;
  tooltip.style.left = left + "px";
  tooltip.style.top = top + "px";
}
function hideTooltip() {
  tipTarget = null;
  tooltip.hidden = true;
}
// An event target is not always an element: focusin can come from the document itself when the
// window gets focus back, and text nodes have no closest() (the "closest is not a function" error
// in earlier logs).
function closestFrom(target, selector) {
  const element = target instanceof Element ? target : target?.parentElement;
  return element ? element.closest(selector) : null;
}
document.addEventListener("pointerover", (event) => {
  const target = closestFrom(event.target, "[data-tip]");
  if (target && target !== tipTarget) placeTooltip(target);
  else if (!target && tipTarget) hideTooltip();
});
document.addEventListener("focusin", (event) => {
  const target = closestFrom(event.target, "[data-tip]");
  if (target) placeTooltip(target);
});
document.addEventListener("focusout", hideTooltip);
document.addEventListener("pointerdown", hideTooltip);

// ---------- Menus (theme and advanced settings) ----------
const themeButton = $("#theme-button");
const themeMenu = $("#theme-menu");
const advancedButton = $("#advanced-button");
const advanced = $("#advanced");

function setMenu(button, menu, open) {
  menu.hidden = !open;
  button.setAttribute("aria-expanded", String(open));
  if (open) {
    hideTooltip();
    menu.querySelector("button:not(:disabled), input")?.focus();
  }
}
function closeMenus(except) {
  if (except !== themeMenu && !themeMenu.hidden) setMenu(themeButton, themeMenu, false);
  if (except !== advanced && !advanced.hidden) setMenu(advancedButton, advanced, false);
}
themeButton.addEventListener("click", () => {
  closeMenus(themeMenu);
  setMenu(themeButton, themeMenu, themeMenu.hidden);
});
advancedButton.addEventListener("click", () => {
  closeMenus(advanced);
  setMenu(advancedButton, advanced, advanced.hidden);
});
document.addEventListener("pointerdown", (event) => {
  if (!closestFrom(event.target, ".menu-anchor")) closeMenus();
});
document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape") return;
  if (!themeMenu.hidden) { setMenu(themeButton, themeMenu, false); themeButton.focus(); }
  if (!advanced.hidden) { setMenu(advancedButton, advanced, false); advancedButton.focus(); }
});

let powerTimer = 0;
function applyTheme(id, { intro = false } = {}) {
  const before = document.documentElement.dataset.theme;
  const applied = window.LittleAlexeyApplyTheme ? window.LittleAlexeyApplyTheme(id) : "wow-v2";
  // Sound set of the theme (0.8.0): music, avatar voice and completion sound switch with it.
  window.LittleAlexeyAudio?.setTheme(applied);
  settings.theme = applied;
  saveSettings();
  buildThemeMenu();
  // Survival: a short «power on» of the window (CSS, transform/opacity only) when the theme is
  // switched on or the app starts with it. Off with «Анимации интерфейса» or reduced motion.
  if (applied === "survival" && (intro || before !== applied)) {
    clearTimeout(powerTimer);
    document.documentElement.dataset.power = "on";
    powerTimer = setTimeout(() => { delete document.documentElement.dataset.power; }, 700);
  }
  if (before !== applied && !intro) logEvent("INFO", "ui", "theme.changed", applied);
}
function applyMotion(on) {
  document.documentElement.dataset.motion = on ? "on" : "off";
  settings.motion = on;
  saveSettings();
  buildThemeMenu();
}
function themePreview(theme) {
  // A small picture of the theme drawn with its own textures (see .theme-preview in style.css);
  // a placeholder uses Classic's textures, dimmed. No separate preview images are needed.
  const preview = document.createElement("span");
  preview.className = "theme-preview";
  preview.setAttribute("aria-hidden", "true");
  preview.dataset.preview = theme.ready ? theme.id : "placeholder";
  preview.append(document.createElement("span"), document.createElement("span"));
  return preview;
}
function buildThemeMenu() {
  const themes = window.LittleAlexeyThemes || [];
  const current = document.documentElement.dataset.theme;
  const items = [];
  const heading = document.createElement("h3");
  heading.textContent = "Тема";
  items.push(heading);
  for (const theme of themes.filter((item) => item.ready)) {
    const selected = current === theme.id;
    const card = document.createElement("button");
    card.type = "button";
    card.className = "theme-card";
    card.setAttribute("role", "menuitemradio");
    card.setAttribute("aria-checked", String(selected));
    const text = document.createElement("span");
    text.className = "theme-card-text";
    const name = document.createElement("strong");
    name.textContent = theme.name;
    const state = document.createElement("small");
    state.textContent = selected ? "Выбрана" : (theme.note || "Доступна");
    text.append(name, state);
    card.append(themePreview(theme), text);
    card.addEventListener("click", () => applyTheme(theme.id));
    items.push(card);
  }
  const upcoming = themes.filter((item) => !item.ready);
  if (upcoming.length) {
    const grid = document.createElement("div");
    grid.className = "theme-slots";
    grid.setAttribute("role", "group");
    grid.setAttribute("aria-label", "Будущие темы");
    for (const theme of upcoming) {
      const slot = document.createElement("button");
      slot.type = "button";
      slot.className = "theme-slot";
      slot.setAttribute("role", "menuitemradio");
      slot.setAttribute("aria-checked", "false");
      slot.setAttribute("aria-disabled", "true");
      slot.disabled = true;
      const name = document.createElement("strong");
      name.textContent = theme.name;
      const state = document.createElement("small");
      state.textContent = theme.status || "В разработке";
      slot.append(themePreview(theme), name, state);
      grid.append(slot);
    }
    items.push(grid);
  }
  items.push(document.createElement("hr"));
  const motion = document.createElement("button");
  motion.type = "button";
  motion.className = "menu-item";
  motion.setAttribute("role", "menuitemcheckbox");
  motion.setAttribute("aria-checked", String(document.documentElement.dataset.motion !== "off"));
  motion.textContent = "Анимации интерфейса";
  motion.addEventListener("click", () => applyMotion(document.documentElement.dataset.motion === "off"));
  items.push(motion);
  themeMenu.replaceChildren(...items);
}

for (const radio of advanced.querySelectorAll('input[name="limit"]')) {
  radio.checked = radio.value === (settings.limit || "strict");
  radio.addEventListener("change", () => { settings.limit = radio.value; saveSettings(); });
}
for (const [id, key, fallback] of [["hdr", "hdr", false], ["playlist-folder", "playlistFolder", true], ["playlist-numbers", "playlistNumbers", true]]) {
  const box = $("#" + id);
  box.checked = settings[key] ?? fallback;
  box.addEventListener("change", () => { settings[key] = box.checked; saveSettings(); });
}

// ---------- Components ----------
const componentNames = { "yt-dlp": "yt-dlp", ffmpeg: "FFmpeg и FFprobe", deno: "Deno", whisper: "Whisper", model: "Модель Whisper" };

function componentState(item) {
  if (item.status === "updated" && !item.previous) return ["restored", "Восстановлено"];
  if (item.status === "updated") return ["updated", "Обновлено"];
  if (item.status === "current") return ["current", "Актуально"];
  if (item.status === "warning") return ["warning", "Используется установленная версия"];
  if (item.status === "fallback") return ["warning", "Проверенная версия"];
  if (item.status === "missing") return ["missing", "Ошибка"];
  if (item.message) return ["notice", "Предупреждение"];
  return ["available", "Готово"];
}

function showComponents(report, update) {
  componentsReady = report.ready;
  whisperReady = ["whisper", "model"].every((name) => report.items.some((item) => item.name === name && item.version));
  componentResults.replaceChildren();
  for (const item of report.items) {
    const [status, label] = componentState(item);
    const row = document.createElement("li");
    row.dataset.status = status;
    const name = document.createElement("strong");
    name.textContent = componentNames[item.name] || item.name;
    const state = document.createElement("span");
    state.textContent = item.previous && item.version ? item.previous + " → " + item.version : (item.version || "нет версии");
    const badge = document.createElement("em");
    badge.className = "component-state";
    badge.textContent = label;
    state.append(" ", badge);
    row.append(name, state);
    if (item.message) {
      const detail = document.createElement("small");
      detail.textContent = item.message;
      row.append(detail);
    }
    componentResults.append(row);
  }
  componentResults.hidden = false;
  const warning = !report.complete || report.items.some((item) => item.message || ["warning", "missing", "fallback"].includes(item.status));
  const updated = report.items.filter((item) => item.status === "updated").length;
  // Status only; «Проверить компоненты» opens the details.
  componentSummaryText.textContent = !report.ready ? "Компоненты недоступны" : warning ? "Есть предупреждения" : "Всё готово к работе";
  componentSummary.dataset.state = !report.ready ? "error" : warning ? "warning" : "ok";
  componentSummary.hidden = false;
  updateMessage.textContent = !report.ready ? "Скачивание недоступно: часть компонентов не работает. Подробности ниже и в журнале."
    : warning ? "Скачивание доступно. Проверь предупреждения ниже."
    : updated ? "Обновлено компонентов: " + updated + ". Следующая загрузка использует новые версии."
    : update ? "Все компоненты актуальны." : "Компоненты для загрузки готовы.";
  downloadButton.dataset.tip = report.ready ? "" : "Скачивание станет доступно, когда yt-dlp, FFmpeg и Deno будут готовы.";
}

// ---------- Component setup window ("Подготовка компонентов") ----------
const setupDialog = $("#setup-dialog");
const setupList = $("#setup-list");
const setupError = $("#setup-error");
const setupRetry = $("#setup-retry");
const setupRows = new Map();
let whisperReady = false;
const setupNames = { "yt-dlp": "yt-dlp", ffmpeg: "FFmpeg и FFprobe", deno: "Deno", whisper: "Whisper (распознавание речи)", model: "Модель Whisper ggml-base" };
const megabytes = (bytes) => (bytes / 1048576).toFixed(bytes < 10485760 ? 1 : 0) + " МБ";

function stepText(step, update) {
  const name = componentNames[step.name] || step.name;
  switch (step.stage) {
    case "download": return `Скачивание ${name}: ${megabytes(step.received || 0)} из ${megabytes(step.total || 0)}`;
    case "retry": return `${name}: повторная попытка. ${step.message || ""}`;
    case "verify": return `${name}: размер и SHA-256 совпали`;
    case "extract": return `${name}: распаковка`;
    case "probe": return `${name}: проверка запуска`;
    default: return (update ? "Проверяем обновления: " : "Проверяем ") + name + "…";
  }
}

function setupRow(name, essential, bytes) {
  let row = setupRows.get(name);
  if (row) return row;
  const li = document.createElement("li");
  li.className = "setup-row";
  li.dataset.state = "waiting";
  const state = document.createElement("span");
  state.className = "state";
  state.setAttribute("aria-hidden", "true");
  const title = document.createElement("strong");
  title.textContent = setupNames[name] || name;
  const size = document.createElement("span");
  size.className = "size";
  size.textContent = bytes ? "загрузка " + megabytes(bytes) : "";
  const status = document.createElement("span");
  status.className = "status";
  status.textContent = "Ожидает проверки";
  const bar = document.createElement("div");
  bar.className = "bar";
  bar.hidden = true;
  bar.setAttribute("role", "progressbar");
  bar.setAttribute("aria-label", "Загрузка " + (setupNames[name] || name));
  const fill = document.createElement("span");
  fill.className = "bar-fill";
  const text = document.createElement("span");
  text.className = "bar-text";
  bar.append(fill, text);
  li.append(state, title, size, status, bar);
  setupList.append(li);
  row = { li, status, bar, text, size };
  setupRows.set(name, row);
  return row;
}

function setupStep(step) {
  const row = setupRows.get(step.name);
  if (!row) return;
  const busy = ["check", "download", "verify", "extract", "probe", "retry"].includes(step.stage);
  row.li.dataset.state = busy ? "busy" : step.stage === "ready" ? "ready" : step.stage === "error" ? "error" : "waiting";
  row.bar.hidden = step.stage !== "download";
  if (step.stage === "download" && step.total) {
    // Real progress from the bytes received; no invented percentage.
    const percent = Math.floor((step.received / step.total) * 100);
    row.bar.style.setProperty("--p", String(percent));
    row.bar.setAttribute("aria-valuenow", String(percent));
    row.text.textContent = percent + "%";
  }
  row.status.textContent = step.stage === "ready" ? "Готово"
    : step.stage === "error" ? (step.message || "Ошибка")
    : stepText(step, false);
}

async function openSetup(names) {
  const presence = await invoke("component_presence").catch(() => []);
  setupList.replaceChildren();
  setupRows.clear();
  for (const item of presence) {
    if (names && !names.includes(item.name)) continue;
    const row = setupRow(item.name, item.essential || (names && names.includes(item.name)), item.present ? 0 : item.downloadBytes);
    if (item.present) { row.li.dataset.state = "ready"; row.status.textContent = "Установлен"; }
  }
  showError(setupError);
  setupRetry.hidden = true;
  if (!setupDialog.open) setupDialog.showModal();
}

function setupFinished(report) {
  if (!setupDialog.open) return;
  const failed = report.items.filter((item) => setupRows.has(item.name) && item.status === "missing");
  if (failed.length) {
    // Each row already shows its own reason; the summary names what is missing.
    for (const item of failed) setupStep({ name: item.name, stage: "error", message: item.message || "Недоступен" });
    setupFailed("Не удалось подготовить: " + failed.map((item) => componentNames[item.name] || item.name).join(", ") + ".",
      failed.some((item) => item.network));
    return;
  }
  $("#setup-lead").textContent = report.complete ? "Компоненты готовы. Можно скачивать видео и распознавать речь." : "Компоненты для загрузки видео готовы.";
  setTimeout(() => { if (setupDialog.open && setupRetry.hidden) setupDialog.close(); }, 1600);
}

const OFFLINE_HINT = "Уже установленные компоненты продолжают работать. Нажми «Повторить», когда соединение восстановится: недокачанные файлы продолжат загружаться с того же места.";

function setupFailed(message, network) {
  showError(setupError, message + (network ? "\n" + OFFLINE_HINT : ""));
  setupRetry.hidden = false;
}

setupRetry.addEventListener("click", async () => {
  if (checkingComponents) return;
  setupRetry.hidden = true;
  showError(setupError);
  checkingComponents = true;
  await checkComponents(false);
});

/** Whisper is installed at the first start (0.9.0); this only repairs it when it is missing. */
async function ensureWhisper(job) {
  if (whisperReady) return true;
  await openSetup(["whisper"]);
  $("#setup-lead").textContent = "Для распознавания речи нужен Whisper.";
  const progress = new Channel();
  progress.onmessage = (step) => { setupStep(step); job.status.textContent = stepText(step, false); };
  try {
    const item = await invoke("ensure_component", { name: "whisper", progress });
    whisperReady = Boolean(item.version);
    if (!whisperReady) setupFailed(item.message || "Whisper недоступен.", item.network);
    else setTimeout(() => setupDialog.open && setupRetry.hidden && setupDialog.close(), 1200);
    return whisperReady;
  } catch (error) {
    setupFailed(String(error));
    return false;
  } finally {
    progress.onmessage = () => {};
  }
}

async function checkComponents(update, { background = false } = {}) {
  if (update) updating = true;
  syncActions();
  if (!background) componentResults.hidden = true;
  const progress = new Channel();
  progress.onmessage = (step) => {
    componentSummary.hidden = false;
    componentSummary.dataset.state = "";
    componentSummaryText.textContent = background ? "Проверка обновлений…" : update ? "Обновление…" : setupDialog.open ? "Подготовка…" : "Проверка…";
    updateMessage.textContent = stepText(step, update);
    setupStep(step);
  };
  try {
    const report = await invoke("check_components", { update, progress });
    showComponents(report, update);
    setupFinished(report);
    if (componentsReady) void loadCapabilities();
  } catch (error) {
    updateMessage.textContent = String(error);
    componentSummary.hidden = false;
    componentSummary.dataset.state = "error";
    componentSummaryText.textContent = "Ошибка проверки";
    logEvent("ERROR", "components", "check.error", String(error));
    if (setupDialog.open) setupFailed(String(error));
    if (!update && !updateDialog.open) updateDialog.showModal();
  } finally {
    progress.onmessage = () => {};
    checkingComponents = false;
    updating = false;
    syncActions();
  }
}

async function loadCapabilities() {
  try {
    const capabilities = await invoke("get_media_capabilities");
    for (const option of formatSelect.querySelectorAll('option[value^="audio:"]')) {
      const format = option.value.slice(6);
      const available = capabilities.audioFormats.includes(format);
      option.disabled = !available;
      option.textContent = option.textContent.replace(" (нет кодера)", "") + (available ? "" : " (нет кодера)");
    }
    if (formatSelect.selectedOptions[0]?.disabled) {
      formatSelect.value = "audio:mp3";
      fillQuality();
    }
    refreshSelects();
  } catch (error) {
    sendUiError("capabilities: " + error);
  }
}

// ---------- Queue ----------
const stageLabels = {
  connecting: "Подключение…",
  downloading: "Скачивание",
  saving: "Сохранение…",
  converting: "Конвертация",
  captions: "Поиск субтитров…",
  audio: "Подготовка звука…",
  model: "Загрузка модели Whisper",
  recognizing: "Распознавание речи…",
};
const manaStages = new Set(["converting", "audio", "model", "recognizing"]);

function trackQueue() {
  const count = tasks.childElementCount;
  queueCount.textContent = count;
  empty.hidden = count > 0;
  clear.hidden = !tasks.querySelector('[data-finished="true"]');
}

function fileName(path) {
  return String(path).split(/[\\/]/).pop();
}

let taskCounter = 0;
function createTask(title, icon, request) {
  const id = ++taskCounter;
  const task = document.createElement("li");
  task.className = "task";
  task.dataset.state = "queued";
  task.dataset.task = String(id);
  const slot = document.createElement("span");
  slot.className = "slot";
  slot.dataset.icon = icon;
  const art = document.createElement("span");
  art.className = "slot-icon";
  const glow = document.createElement("span");
  glow.className = "slot-glow";
  const flash = document.createElement("span");
  flash.className = "slot-flash";
  slot.append(art, glow, flash);
  const plate = document.createElement("div");
  plate.className = "nameplate";
  const name = document.createElement("strong");
  name.className = "task-title";
  name.textContent = title;
  name.title = title;
  const line = document.createElement("p");
  line.className = "task-line";
  const status = document.createElement("span");
  status.className = "task-status";
  status.textContent = "В очереди";
  const details = document.createElement("span");
  details.className = "task-meta";
  const audio = request.output.kind === "audio" ? formatInfo["audio:" + request.output.format].badge : null;
  details.textContent = audio ? " · " + audio : "";
  line.append(status, details);
  const bar = document.createElement("div");
  bar.className = "bar";
  bar.hidden = true;
  bar.setAttribute("role", "progressbar");
  bar.setAttribute("aria-label", "Прогресс — " + title);
  bar.setAttribute("aria-valuemin", "0");
  bar.setAttribute("aria-valuemax", "100");
  const fill = document.createElement("span");
  fill.className = "bar-fill";
  const pip = document.createElement("span");
  pip.className = "bar-pip";
  const barText = document.createElement("span");
  barText.className = "bar-text";
  bar.append(fill, pip, barText);
  plate.append(name, line, bar);
  // One small action button on the right: «Отменить загрузку» while the task waits or runs,
  // «Повторить» after a cancel. Its look comes from each theme's stylesheet.
  const action = document.createElement("button");
  action.type = "button";
  action.className = "task-action";
  task.append(slot, plate, action);
  tasks.prepend(task);
  trackQueue();
  const output = request.output;
  logEvent("INFO", "queue", "task.created", [icon, output.kind, output.container || output.format, request.playlist ? "плейлист" : null].filter(Boolean).join(" · "), id);
  const job = { id, task, slot, name, line, status, bar, fill, pip, barText, details, request, action, title, shown: 0, target: 0 };
  setTaskAction(job, "cancel");
  action.addEventListener("click", () => (action.dataset.action === "retry" ? retryTask(job) : cancelTask(job)));
  return job;
}

const ACTION_GLYPHS = {
  cancel: '<svg viewBox="0 0 10 10" aria-hidden="true"><path d="M2 2l6 6M8 2L2 8"/></svg>',
  retry: '<svg viewBox="0 0 10 10" aria-hidden="true"><path d="M8.2 4.2A3.3 3.3 0 1 0 8 6.6"/><path d="M8.6 1.6v2.8H5.8"/></svg>',
};
function setTaskAction(job, kind) {
  const button = job.action;
  if (!kind) {
    button.hidden = true;
    delete button.dataset.action;
    return;
  }
  const label = kind === "retry" ? "Повторить загрузку" : "Отменить загрузку";
  button.hidden = false;
  button.disabled = false;
  button.dataset.action = kind;
  button.dataset.tip = label;
  button.setAttribute("aria-label", label + " — " + job.title);
  button.innerHTML = ACTION_GLYPHS[kind];
}

// The engine stops only this task's processes and removes only its temporary files; a file that
// was already saved is never deleted. A waiting task is simply taken out of the queue.
async function cancelTask(job) {
  if (job.cancelRequested || job.task.dataset.finished === "true") return;
  job.cancelRequested = true;
  job.action.disabled = true;
  const waiting = pending.indexOf(job);
  if (waiting >= 0) {
    pending.splice(waiting, 1);
    logEvent("INFO", "queue", "task.cancelled", "отменена в очереди, до запуска", job.id);
    finishCancelled(job, false);
    return;
  }
  job.task.dataset.cancelling = "true";
  job.status.textContent = "Отмена…";
  logEvent("INFO", "queue", "task.cancel_requested", "отмена активной задачи", job.id);
  if (job.started) {
    // The engine registers the task a moment after download_video is called; until then it
    // answers "notRunning", so the request is repeated while the task is still unfinished.
    for (let attempt = 0; attempt < 40 && job.task.dataset.finished !== "true"; attempt++) {
      let answer = "notRunning";
      try {
        answer = await invoke("cancel_download", { task: job.id });
      } catch (error) {
        logEvent("WARN", "queue", "task.cancel_failed", String(error), job.id);
        break;
      }
      if (answer !== "notRunning") break;
      await new Promise((resolve) => setTimeout(resolve, 150));
    }
  }
  // The task card changes when download_video answers (see runQueue): a download that finished
  // at the same moment stays finished.
}

function finishCancelled(job, saved, result = null) {
  smoothing.delete(job);
  delete job.task.dataset.cancelling;
  job.task.dataset.state = "cancelled";
  job.status.textContent = "Отменено";
  job.details.classList.remove("task-error");
  if (saved && result) {
    job.name.textContent = fileName(result.file);
    job.name.title = result.file;
    job.details.textContent = " · файл сохранён, субтитры не созданы";
    job.line.title = [result.file, result.warning].filter(Boolean).join("\n");
  } else {
    job.details.textContent = "";
    job.line.title = "";
  }
  job.bar.hidden = true;
  job.details.hidden = false;
  job.task.dataset.finished = "true";
  setTaskAction(job, "retry");
  announcements.textContent = "Загрузка отменена.";
  trackQueue();
}

function retryTask(job) {
  if (job.task.dataset.state !== "cancelled") return;
  logEvent("INFO", "queue", "task.retry", "повторный запуск после отмены", job.id);
  job.cancelRequested = false;
  job.started = false;
  job.celebrated = false;
  delete job.task.dataset.finished;
  job.task.dataset.state = "queued";
  job.status.textContent = "В очереди";
  job.details.textContent = "";
  setTaskAction(job, "cancel");
  trackQueue();
  enqueue(job);
}

// SmoothStatusBar: every frame value = lerp(value, target, 0.25 × dt × 60), as in the game.
const smoothing = new Set();
let smoothFrame = 0;
function drawBar(job) {
  job.bar.style.setProperty("--p", Math.max(0, Math.min(100, job.shown)).toFixed(2));
}
function smoothStep(time) {
  const dt = Math.min(0.1, (time - (smoothStep.last || time)) / 1000);
  smoothStep.last = time;
  for (const job of smoothing) {
    const instant = document.documentElement.dataset.motion === "off";
    job.shown = instant ? job.target : job.shown + (job.target - job.shown) * Math.min(1, 0.25 * dt * 60);
    if (Math.abs(job.target - job.shown) / 100 < 0.00001 || Math.abs(job.target - job.shown) < 0.05) {
      job.shown = job.target;
      smoothing.delete(job);
    }
    drawBar(job);
  }
  smoothFrame = smoothing.size ? requestAnimationFrame(smoothStep) : 0;
  if (!smoothFrame) smoothStep.last = 0;
}
function setBarTarget(job, value, instant = false) {
  job.target = value;
  if (instant) {
    job.shown = value;
    smoothing.delete(job);
    drawBar(job);
    return;
  }
  smoothing.add(job);
  if (!smoothFrame) smoothFrame = requestAnimationFrame(smoothStep);
}

function showProgress(job, stage, percent) {
  job.task.dataset.state = "active";
  job.status.textContent = stageLabels[stage] ?? stage;
  job.details.hidden = true;
  job.bar.hidden = false;
  const kind = manaStages.has(stage) ? "channel" : "cast";
  if (job.bar.dataset.kind !== kind || job.stage !== stage) setBarTarget(job, 0, true);
  job.stage = stage;
  job.bar.dataset.kind = kind;
  if (percent == null) {
    job.bar.dataset.indeterminate = "true";
    job.bar.removeAttribute("aria-valuenow");
    job.barText.textContent = "";
    setBarTarget(job, 100, true);
  } else {
    // A new stream (video, then audio) starts from zero: the bar jumps back instead of sliding.
    if (job.bar.dataset.indeterminate === "true" || percent < job.target - 5) setBarTarget(job, 0, true);
    job.bar.dataset.indeterminate = "false";
    setBarTarget(job, percent);
    job.bar.setAttribute("aria-valuenow", String(percent));
    job.barText.textContent = percent + "%";
  }
}

/** Exactly the text of little_alexey_engine::cancel::CANCELLED. */
const CANCELLED_TEXT = "Загрузка отменена.";

function enqueue(job) {
  pending.push(job);
  announcements.textContent = "Добавлено в очередь.";
  void runQueue();
}

async function runQueue() {
  if (processing) return;
  processing = true;
  syncActions();
  try {
    while (pending.length) {
      const job = pending.shift();
      const channel = new Channel();
      channel.onmessage = ({ stage, percent }) => { if (!job.cancelRequested) showProgress(job, stage, percent); };
      showProgress(job, "connecting", null);
      let cancelled = false;
      try {
        if (job.request.captions?.recognize && !whisperReady) {
          const ok = await ensureWhisper(job);
          if (!ok) logEvent("WARN", "components", "whisper.unavailable", "распознавание речи будет пропущено", job.id);
        }
        if (job.cancelRequested) {
          // Cancelled while the Whisper component was being prepared: the download never starts.
          cancelled = true;
          logEvent("INFO", "queue", "task.cancelled", "отменена до начала скачивания", job.id);
          finishCancelled(job, false);
          continue;
        }
        job.started = true;
        const result = await invoke("download_video", { request: job.request, task: job.id, progress: channel });
        if (result.cancelled === true) {
          // Cancelled after the file was saved (subtitles or speech step): the file stays, no
          // completion sound.
          cancelled = true;
          logEvent("INFO", "queue", "task.cancelled", "отменена после сохранения файла", job.id);
          finishCancelled(job, true, result);
          continue;
        }
        // The completion sound and toast follow only the backend's confirmation that the final
        // file is on disk (saved = true), once per task id.
        if (result.saved === true) celebrate(job, result);
        job.name.textContent = fileName(result.file);
        job.name.title = result.file;
        job.task.dataset.state = result.warning ? "warning" : "done";
        logEvent(result.warning ? "WARN" : "INFO", "queue", "task.finished", result.warning ? "готово с предупреждением" : "готово", job.id);
        job.status.textContent = result.warning ? "Готово с предупреждением" : "Готово";
        if (result.kind === "audio") job.slot.dataset.icon = "audio";
        smoothing.delete(job);
        if (result.subtitle) {
          const badge = document.createElement("span");
          badge.className = "badge";
          badge.dataset.tip = (result.recognized ? "Речь распознана: " : "Субтитры: ") + fileName(result.subtitle);
          job.slot.append(badge);
        }
        const parts = [result.quality, result.subtitle ? (result.recognized ? "речь распознана" : "субтитры .srt") : null, result.warning]
          .filter(Boolean);
        job.details.textContent = parts.length ? " · " + parts.join(" · ") : "";
        job.line.title = [result.file, result.quality, result.subtitle, result.warning].filter(Boolean).join("\n");
        announcements.textContent = job.status.textContent + ". " + job.details.textContent;
      } catch (error) {
        if (String(error) === CANCELLED_TEXT) {
          cancelled = true;
          logEvent("INFO", "queue", "task.cancelled", "загрузка отменена", job.id);
          finishCancelled(job, false);
          continue;
        }
        job.task.dataset.state = "error";
        logEvent("ERROR", "queue", "task.failed", "загрузка завершилась ошибкой", job.id);
        job.status.textContent = "Ошибка";
        job.details.textContent = " · " + String(error);
        job.line.title = String(error);
        job.details.classList.add("task-error");
        smoothing.delete(job);
        announcements.textContent = "Загрузка завершилась ошибкой.";
      } finally {
        channel.onmessage = () => {};
        if (!cancelled) {
          delete job.task.dataset.cancelling;
          setTaskAction(job, null);
          job.bar.hidden = true;
          job.details.hidden = false;
          job.task.dataset.finished = "true";
          job.task.dataset.flash = job.task.dataset.state;
          setTimeout(() => { delete job.task.dataset.flash; }, 1300);
          trackQueue();
        }
      }
    }
  } finally {
    processing = false;
    syncActions();
  }
}

function baseRequest(url) {
  return {
    url,
    directory: saveFolder,
    output: outputRequest(),
    captions: captions.checked ? { language: $("#language").value, recognize: $("#speech").checked } : null,
  };
}

// ---------- Playlists ----------
const choiceDialog = $("#choice-dialog");
const playlistDialog = $("#playlist-dialog");
const playlistList = $("#playlist-list");
const playlistMeta = $("#playlist-meta");
const playlistSelected = $("#playlist-selected");
const playlistDownload = $("#playlist-download");
let playlistToken = 0;
let playlistData = null;

function duration(seconds) {
  if (seconds == null) return "";
  const total = Math.round(seconds);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

function countSelection() {
  const boxes = [...playlistList.querySelectorAll("input:checked")];
  playlistSelected.textContent = "Выбрано: " + boxes.length;
  playlistDownload.disabled = boxes.length === 0;
  playlistDownload.firstElementChild.textContent = boxes.length ? `Скачать выбранное (${boxes.length})` : "Скачать выбранное";
}

function renderPlaylist(playlist, post = null) {
  playlistData = playlist;
  playlistData.post = post;
  $("#playlist-title span").textContent = playlist.title;
  const unavailable = playlist.entries.filter((entry) => !entry.available && !entry.photo).length;
  playlistMeta.textContent = [
    "Найдено: " + playlist.count + (playlist.truncated ? " (показаны первые " + playlist.count + ")" : ""),
    playlist.totalDuration != null ? "длительность " + duration(playlist.totalDuration) : null,
    unavailable ? "недоступно: " + unavailable : null,
  ].filter(Boolean).join(" · ");
  const rows = playlist.entries.map((entry) => {
    const row = document.createElement("li");
    const label = document.createElement("label");
    const box = document.createElement("input");
    box.type = "checkbox";
    box.className = "wow-check";
    box.value = String(entry.index);
    box.disabled = !entry.available;
    box.checked = entry.available && entry.duplicateOf == null
      && (playlist.preferred == null || playlist.preferred === entry.index);
    box.addEventListener("change", countSelection);
    const number = document.createElement("span");
    number.className = "number";
    number.textContent = entry.index;
    const title = document.createElement("span");
    title.className = "title";
    title.textContent = entry.title || (entry.available ? "Без названия" : "Недоступное видео");
    title.title = title.textContent;
    const length = document.createElement("span");
    length.className = "length";
    if (entry.photo) {
      length.className = "flag";
      length.textContent = "Фото — пропущено";
      row.className = "unavailable";
    } else if (!entry.available) {
      length.className = "flag";
      length.textContent = "Недоступно";
      row.className = "unavailable";
    } else if (entry.duplicateOf != null) {
      length.className = "flag";
      length.textContent = "Повтор №" + entry.duplicateOf;
    } else {
      length.textContent = duration(entry.duration);
    }
    label.append(box, number, title, length);
    row.append(label);
    return row;
  });
  playlistList.replaceChildren(...rows);
  $("#playlist-tools").hidden = false;
  $("#playlist-options").hidden = false;
  $("#playlist-folder-label").textContent = "Отдельная папка «" + playlist.title + "»";
  $("#playlist-folder-now").checked = settings.playlistFolder ?? true;
  $("#playlist-numbers-now").checked = settings.playlistNumbers ?? true;
  countSelection();
}

function openPost(url, site, post) {
  ++playlistToken;
  showError($("#playlist-error"));
  if (!playlistDialog.open) playlistDialog.showModal();
  renderPlaylist(post, { url, site });
  const photos = post.entries.filter((entry) => entry.photo).length;
  playlistMeta.textContent = ["Видео в публикации: " + (post.videos ?? post.count),
    photos ? "фото пропущено: " + photos : null,
    post.totalDuration != null ? "длительность " + duration(post.totalDuration) : null].filter(Boolean).join(" · ");
}

async function openPlaylist(url) {
  const token = ++playlistToken;
  playlistData = null;
  $("#playlist-title span").textContent = "Плейлист";
  playlistMeta.textContent = "Загрузка списка…";
  playlistList.replaceChildren();
  $("#playlist-tools").hidden = true;
  $("#playlist-options").hidden = true;
  showError($("#playlist-error"));
  playlistDownload.disabled = true;
  playlistDownload.firstElementChild.textContent = "Скачать выбранное";
  if (!playlistDialog.open) playlistDialog.showModal();
  try {
    const playlist = await invoke("inspect_playlist", { url });
    if (token !== playlistToken || !playlistDialog.open) return;
    renderPlaylist(playlist);
  } catch (error) {
    if (token !== playlistToken) return;
    playlistMeta.textContent = "";
    showError($("#playlist-error"), String(error));
  }
}

$("#playlist-all").addEventListener("click", () => {
  for (const box of playlistList.querySelectorAll("input:not(:disabled)")) box.checked = true;
  countSelection();
});
$("#playlist-none").addEventListener("click", () => {
  for (const box of playlistList.querySelectorAll("input")) box.checked = false;
  countSelection();
});

playlistDialog.addEventListener("close", () => {
  const token = playlistToken;
  playlistToken++;
  if (playlistDialog.returnValue !== "download" || !playlistData || token === 0) return;
  const chosen = new Set([...playlistList.querySelectorAll("input:checked")].map((box) => Number(box.value)));
  const entries = playlistData.entries.filter((entry) => chosen.has(entry.index) && entry.available);
  const folder = $("#playlist-folder-now").checked ? playlistData.title : null;
  const numbers = $("#playlist-numbers-now").checked;
  const digits = Math.max(2, String(playlistData.count).length);
  const post = playlistData.post;
  for (const entry of entries) {
    // A video that exists only inside the post (a Pinterest carousel) is taken by its position.
    const request = baseRequest(entry.url || (post && post.url));
    if (!entry.url) request.item = entry.index;
    request.playlist = { folder, number: numbers ? entry.index : null, digits };
    const label = post
      ? `${post.site} · ${post.site === "Instagram" || !entry.title ? `элемент ${entry.index} из ${playlistData.count}` : entry.title}`
      : `${entry.index}. ${entry.title || "Видео"}`;
    enqueue(createTask(label, post ? siteIcons[post.site] : "youtube", request));
  }
  announcements.textContent = "В очередь добавлено видео: " + entries.length;
});

function askPlaylistChoice() {
  return new Promise((resolve) => {
    choiceDialog.returnValue = "cancel";
    choiceDialog.addEventListener("close", () => resolve(choiceDialog.returnValue), { once: true });
    choiceDialog.showModal();
  });
}

// ---------- Instagram caption ----------
copyCaption.addEventListener("click", async () => {
  if (copyCaption.getAttribute("aria-busy") === "true") return;
  copyCaption.setAttribute("aria-busy", "true");
  copyCaption.dataset.tip = "Получаем текст публикации…";
  try {
    await invoke("copy_instagram_caption", { url: videoUrl.value.trim() });
    showToast("Текст скопирован");
  } catch (error) {
    showToast(String(error), "error");
  } finally {
    copyCaption.removeAttribute("aria-busy");
    copyCaption.dataset.tip = "Скопировать текст публикации";
  }
});

// ---------- Several links at once (0.9.0) ----------
// Pasting text with two or more links turns the field into a short list: every link is checked
// (supported or not), exact duplicates are dropped, links can be removed one by one, and
// «Скачать все (N)» queues each supported link as its own task with the current settings.
const batchBox = $("#batch");
const batchList = $("#batch-list");
const batchCount = $("#batch-count");
let batch = [];

/** Every http(s) link in a pasted text, in order, without trailing punctuation; exact duplicates once. */
function parseLinks(text) {
  const found = [];
  for (const match of String(text).matchAll(/https?:\/\/[^\s<>"'«»]+/gi)) {
    let link = match[0].replace(/[),.;:!?\]}>]+$/, "");
    // A closing parenthesis that belongs to the link (Wikipedia style) stays.
    if (match[0].endsWith(")") && (link.match(/\(/g) || []).length > (link.match(/\)/g) || []).length) link += ")";
    if (!found.includes(link)) found.push(link);
  }
  return found;
}

function shortLink(url) {
  const parsed = parseUrl(url);
  if (!parsed) return url;
  const rest = (parsed.pathname + parsed.search).replace(/^\/$/, "");
  return parsed.hostname.replace(/^www\./, "") + (rest.length > 48 ? rest.slice(0, 46) + "…" : rest);
}

function syncBatchLabel() {
  const ready = batch.filter((item) => item.site).length;
  if (batch.length) downloadLabel.textContent = `Скачать все (${ready})`;
}

function renderBatch() {
  batchBox.hidden = batch.length === 0;
  videoUrl.hidden = false;
  batchList.replaceChildren();
  const ready = batch.filter((item) => item.site).length;
  const unsupported = batch.length - ready;
  batchCount.textContent = `Ссылок: ${batch.length}` + (unsupported ? ` · не поддерживается: ${unsupported}` : "");
  batch.forEach((item, index) => {
    const row = document.createElement("li");
    row.className = "batch-row";
    row.dataset.supported = String(Boolean(item.site));
    const icon = document.createElement("span");
    icon.className = "glyph";
    icon.dataset.icon = item.site ? siteIcons[item.site] : "link";
    icon.setAttribute("aria-hidden", "true");
    const text = document.createElement("span");
    text.className = "batch-url";
    text.textContent = shortLink(item.url);
    text.title = item.url;
    row.append(icon, text);
    if (!item.site) {
      const mark = document.createElement("em");
      mark.className = "batch-unsupported";
      mark.textContent = "не поддерживается";
      row.append(mark);
    }
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "batch-remove";
    remove.textContent = "×";
    remove.setAttribute("aria-label", "Убрать ссылку " + shortLink(item.url));
    remove.addEventListener("click", () => {
      batch.splice(index, 1);
      settleBatch();
      (batchList.querySelectorAll(".batch-remove")[Math.min(index, batch.length - 1)] || videoUrl).focus();
    });
    row.append(remove);
    batchList.append(row);
  });
  syncBatchLabel();
  if (!batch.length) fillQuality();
}

/** One link left: the ordinary single-link form again. */
function settleBatch() {
  if (batch.length === 1) {
    videoUrl.value = batch[0].url;
    batch = [];
  }
  renderBatch();
  syncInstagram();
}

/** Adds links to the list; returns false when the text holds at most one link and no list is open. */
function addLinks(text) {
  const links = parseLinks(text);
  const typed = parseLinks(videoUrl.value);
  const all = [...batch.map((item) => item.url)];
  for (const link of [...typed, ...links]) if (!all.includes(link)) all.push(link);
  if (all.length < 2) return false;
  batch = all.map((url) => ({ url, site: siteFor(url) }));
  videoUrl.value = "";
  showUrlError();
  renderBatch();
  syncInstagram();
  return true;
}

videoUrl.addEventListener("paste", (event) => {
  const text = event.clipboardData?.getData("text") || "";
  if (parseLinks(text).length && (parseLinks(text).length > 1 || batch.length || parseLinks(videoUrl.value).length)) {
    if (addLinks(text)) event.preventDefault();
  }
});
$("#batch-clear").addEventListener("click", () => {
  batch = [];
  renderBatch();
  videoUrl.focus();
});

// ---------- Form ----------
videoUrl.addEventListener("input", () => {
  showUrlError();
  // Links typed or dropped with spaces between them become a list too.
  if (/\s/.test(videoUrl.value.trim()) && parseLinks(videoUrl.value).length > 1) addLinks("");
  syncInstagram();
});
captions.addEventListener("change", syncCaptions);
$("#language").addEventListener("change", (event) => { settings.language = event.target.value; saveSettings(); });
$("#speech").addEventListener("change", (event) => { settings.speech = event.target.checked; saveSettings(); });

document.querySelector("#paste").addEventListener("click", async () => {
  try {
    const value = (await navigator.clipboard.readText()).trim();
    if (value && (parseLinks(value).length > 1 || batch.length) && addLinks(value)) {
      // Several links: the list is shown.
    } else if (value) {
      videoUrl.value = value;
      showUrlError();
    } else {
      showUrlError("В буфере обмена нет ссылки.", false);
    }
  } catch {
    showUrlError("Вставь ссылку в поле клавишами Ctrl+V.", false);
  }
  syncInstagram();
  videoUrl.focus();
});

folderButton.addEventListener("click", async () => {
  folderButton.disabled = true;
  try {
    const path = await invoke("pick_folder", { current: saveFolder || null });
    if (path) setFolder(path);
  } catch (error) {
    showError(folderError, String(error));
  } finally {
    folderButton.disabled = false;
    folderButton.focus();
  }
});

function waitClose(dialog) {
  return dialog.open ? new Promise((resolve) => dialog.addEventListener("close", resolve, { once: true })) : Promise.resolve();
}

/**
 * Queues one link with the current settings: a playlist, a carousel or a channel opens its choice
 * dialog first. In a batch the next link waits until that dialog is closed. Returns what happened:
 * "queued", "post" (carousel dialog), "playlist" (playlist dialog), "cancel" or "error".
 */
async function queueLink(url, site, { inBatch = false } = {}) {
  let kind = linkKind(url);
  if (kind === "videoInPlaylist") {
    const choice = await askPlaylistChoice();
    if (choice === "cancel") return "cancel";
    kind = choice === "playlist" ? "playlist" : "video";
  }
  if (kind === "playlist") {
    if (!inBatch) {
      void openPlaylist(url);
      return "playlist";
    }
    const opened = openPlaylist(url);
    await waitClose(playlistDialog);
    await opened;
    return "playlist";
  }
  // A Pinterest pin, a VK page or an Instagram post (carousel) can hold several videos: show them
  // instead of taking the first. Photos of a carousel are listed but never queued.
  if (site === "Pinterest" || site === "VK Видео" || (site === "Instagram" && isInstagramCarouselLink(url))) {
    downloadButton.disabled = true;
    downloadButton.setAttribute("aria-busy", "true");
    let post = null;
    try {
      post = await invoke("inspect_post", { url });
    } catch {
      // The download itself reports the problem in the queue, with «Повторить».
    } finally {
      downloadButton.removeAttribute("aria-busy");
      syncActions();
    }
    const videos = post ? (post.videos ?? post.count) : 1;
    if (post && videos === 0) {
      if (inBatch) showToast(site + ": в публикации нет видео, только фотографии.", "error");
      else showUrlError("В публикации нет видео: только фотографии.", false);
      return "error";
    }
    if (post && videos > 1) {
      openPost(url, site, post);
      if (inBatch) await waitClose(playlistDialog);
      return "post";
    }
    if (post && videos === 1) {
      // One video among photos: queue exactly that item.
      const entry = post.entries.find((item) => item.available && item.duplicateOf == null);
      const request = baseRequest(entry.url || url);
      if (!entry.url) request.item = entry.index;
      const label = (request.output.kind === "audio" ? "Аудио" : "Видео") + " с " + site;
      enqueue(createTask(label, siteIcons[site], request));
      return "queued";
    }
  }
  const request = baseRequest(url);
  const label = (request.output.kind === "audio" ? "Аудио" : "Видео") + " с " + site;
  enqueue(createTask(label, siteIcons[site], request));
  return "queued";
}

let batchRunning = false;
form.addEventListener("submit", async (event) => {
  event.preventDefault();
  if (downloadButton.disabled || batchRunning) return;
  if (batch.length) {
    const links = batch.filter((item) => item.site);
    if (!links.length) {
      showUrlError("Среди ссылок нет поддерживаемых: нужны YouTube, Instagram, Pinterest или VK Видео.");
      return;
    }
    if (!saveFolder) {
      showError(folderError, "Выбери папку сохранения.");
      folderButton.focus();
      return;
    }
    showUrlError();
    batch = batch.filter((item) => !item.site);   // unsupported links stay visible until removed
    renderBatch();
    batchRunning = true;
    try {
      for (const item of links) await queueLink(item.url, item.site, { inBatch: true });
    } finally {
      batchRunning = false;
    }
    announcements.textContent = "В очередь добавлено ссылок: " + links.length;
    if (!batch.length) videoUrl.focus();
    return;
  }
  const url = videoUrl.value.trim();
  const site = siteFor(url);
  if (!site) {
    showUrlError(url ? "Нужна ссылка YouTube, Instagram, Pinterest или VK Видео." : "Вставь ссылку на видео.");
    videoUrl.focus();
    return;
  }
  if (!saveFolder) {
    showError(folderError, "Выбери папку сохранения.");
    folderButton.focus();
    return;
  }
  showUrlError();
  // As before 0.9.0: a queued link or an opened carousel clears the field; a playlist, a cancelled
  // choice or a post without videos keeps it.
  const result = await queueLink(url, site);
  if (result === "queued" || result === "post") {
    videoUrl.value = "";
    syncInstagram();
    if (result === "queued") videoUrl.focus();
  }
});

clear.addEventListener("click", () => {
  for (const task of tasks.querySelectorAll('[data-finished="true"]')) task.remove();
  trackQueue();
  if (clear.hidden) videoUrl.focus();
});

updateButton.addEventListener("click", () => {
  if (updateButton.disabled) return;
  showError(logError);
  updateDialog.showModal();
  void checkComponents(true);
});
$("#open-log").addEventListener("click", () => {
  showError(logError);
  invoke("open_log").catch((error) => showError(logError, String(error)));
});

/** One journal entry point for the window (level, subsystem, event, task). */
function logEvent(level, subsystem, event, message, task = null) {
  invoke("log_event", { level, subsystem, event, message: String(message).slice(0, 2000), task }).catch(() => {});
}

function sendUiError(message) {
  invoke("log_ui_error", { message: String(message).slice(0, 2000) }).catch(() => {});
}
window.addEventListener("error", (event) => sendUiError(event.message));
window.addEventListener("unhandledrejection", (event) => sendUiError(event.reason));

// ---------- Talking head: animated portrait, greeting lines, completion toast ----------
const avatarButton = $("#avatar");
const avatarVideo = $("#avatar-video");
const avatarStatic = $("#avatar-static");
const audioApi = window.LittleAlexeyAudio;
const avatarSources = ["assets/avatar/alexey-talkinghead.webm", "assets/avatar/alexey-talkinghead-onbg.webm"];
let avatarSource = 0;

function avatarFallback() {
  avatarSource++;
  if (avatarSource < avatarSources.length) {
    avatarVideo.src = avatarSources[avatarSource];
    avatarVideo.play().catch(() => {});
    return;
  }
  // Both videos failed: the approved still portrait stays in the frame.
  avatarVideo.hidden = true;
  avatarVideo.removeAttribute("src");
  avatarVideo.load();
  avatarStatic.hidden = false;
  logEvent("WARN", "media", "avatar.fallback", "видео портрета недоступно, показан статичный портрет");
}
avatarVideo.addEventListener("error", () => {
  logEvent("WARN", "media", "avatar.error", "не удалось воспроизвести " + (avatarSources[avatarSource] || "").split("/").pop() + (avatarVideo.error ? " (код " + avatarVideo.error.code + ")" : ""));
  avatarFallback();
});
avatarVideo.src = avatarSources[0];
avatarVideo.play().catch(() => {});

// One video element for the whole session: it is never re-created, so queue updates, theme
// switches and dialogs never restart it. It pauses while the window is minimised or hidden.
let minimised = false;
function syncAvatarPlayback() {
  if (avatarVideo.hidden || !avatarVideo.src) return;
  if (document.hidden || minimised) avatarVideo.pause();
  else avatarVideo.play().catch(() => {});
}
document.addEventListener("visibilitychange", syncAvatarPlayback);
try {
  const appWindow = window.__TAURI__?.window?.getCurrentWindow?.();
  if (appWindow) {
    appWindow.onResized(() => {
      appWindow.isMinimized().then((value) => { minimised = value; syncAvatarPlayback(); }).catch(() => {});
    }).catch(() => {});
  }
} catch {
  // Visibility events alone still pause the portrait.
}

avatarButton.addEventListener("click", () => {
  hideTooltip();
  avatarButton.dataset.talking = "true";
  clearTimeout(avatarButton.talkTimer);
  avatarButton.talkTimer = setTimeout(() => { delete avatarButton.dataset.talking; }, 900);
  audioApi?.playVoice();
});

const musicToggle = $("#music");
musicToggle.addEventListener("change", () => {
  settings.music = musicToggle.checked;
  saveSettings();
  audioApi?.setMusic(musicToggle.checked);
});

const questToast = $("#quest-toast");
const questToastFile = $("#quest-toast-file");
const toastQueue = [];
let toastBusy = false;
function celebrate(job, result) {
  if (job.celebrated) return;
  job.celebrated = true;
  audioApi?.questComplete(job.id);
  toastQueue.push({ file: fileName(result.file), icon: result.kind === "audio" ? "audio" : "download" });
  if (toastQueue.length > 3) toastQueue.splice(0, toastQueue.length - 3);
  if (!toastBusy) nextQuestToast();
}
function nextQuestToast() {
  const item = toastQueue.shift();
  if (!item) { toastBusy = false; return; }
  toastBusy = true;
  questToastFile.textContent = item.file;
  questToast.dataset.icon = item.icon;
  questToast.hidden = true;
  void questToast.offsetWidth;
  questToast.hidden = false;
  // WorldQuestCompleteAlert: in 0,2 s, hold 4,05 s, out 1,5 s. A queued toast shortens the hold.
  const hold = toastQueue.length ? 1600 : 4050;
  questToast.dataset.phase = "in";
  clearTimeout(questToast.timer);
  questToast.timer = setTimeout(() => {
    questToast.dataset.phase = "out";
    questToast.timer = setTimeout(() => { questToast.hidden = true; nextQuestToast(); }, toastQueue.length ? 400 : 1500);
  }, 200 + hold);
}

// ---------- Diagnostics: indicator, journal window, support report ----------
const diagIndicator = $("#diag-indicator");
const diagIndicatorText = $("#diag-indicator-text");
async function refreshDiagnostics() {
  try {
    const status = await invoke("diagnostics_status");
    const state = status.state === "failed" ? "failed" : status.state === "off" ? "off" : status.errors > 0 ? "problems" : "recording";
    const text = state === "failed" ? "Журнал: запись на диск не удаётся"
      : state === "off" ? "Журнал не открыт"
      : state === "problems" ? `Журнал записывается · ошибок в сеансе: ${status.errors}, предупреждений: ${status.warnings}`
      : `Журнал записывается · сеанс ${status.session}`;
    diagIndicator.dataset.state = state;
    diagIndicator.dataset.tip = text;
    diagIndicatorText.textContent = text;
  } catch {
    diagIndicator.dataset.state = "off";
    diagIndicator.dataset.tip = "Журнал недоступен";
  }
}
setInterval(refreshDiagnostics, 10000);

const journalDialog = $("#journal-dialog");
const journalLines = $("#journal-lines");
const journalMeta = $("#journal-meta");
const journalOlder = $("#journal-older");
const JOURNAL_PAGE = 200;
const JOURNAL_MAX_LINES = 1000;
let journalSkip = 0;

function journalLevels() {
  return [...journalDialog.querySelectorAll("[data-level]")].filter((box) => box.checked).map((box) => box.dataset.level);
}
function journalLine(entry) {
  const line = document.createElement("p");
  line.className = "chat-line";
  line.dataset.level = entry.level;
  const time = document.createElement("time");
  time.textContent = "[" + new Date(entry.time).toLocaleTimeString("ru-RU") + "] ";
  const sub = document.createElement("span");
  sub.className = "sub";
  sub.textContent = "[" + entry.subsystem + (entry.task != null ? " #" + entry.task : "") + "] ";
  line.append(time, sub, entry.text);
  return line;
}
async function loadJournal(older) {
  const levels = journalLevels();
  if (!older) { journalSkip = 0; journalLines.replaceChildren(); }
  if (!levels.length) {
    const empty = document.createElement("p");
    empty.className = "chat-empty";
    empty.textContent = "Выбери хотя бы один уровень записей.";
    journalLines.replaceChildren(empty);
    journalOlder.hidden = true;
    journalMeta.textContent = "";
    return;
  }
  try {
    const page = await invoke("read_log", { levels, skip: journalSkip, limit: JOURNAL_PAGE });
    journalSkip += page.entries.length;
    // Entries come newest first; the log reads top to bottom like the game's chat.
    const nodes = page.entries.slice().reverse().map(journalLine);
    const height = journalLines.scrollHeight;
    journalLines.prepend(...nodes);
    if (older) journalLines.scrollTop += journalLines.scrollHeight - height;
    else journalLines.scrollTop = journalLines.scrollHeight;
    const shown = journalLines.childElementCount;
    journalOlder.hidden = !page.hasMore || shown >= JOURNAL_MAX_LINES;
    journalMeta.textContent = `Показано ${shown} из ${page.matched}` + (page.hasMore && shown >= JOURNAL_MAX_LINES ? " · остальное в папке журналов" : "");
    if (!page.matched) {
      const empty = document.createElement("p");
      empty.className = "chat-empty";
      empty.textContent = "Записей с такими уровнями нет.";
      journalLines.replaceChildren(empty);
    }
  } catch (error) {
    journalMeta.textContent = String(error);
  }
}
$("#open-journal").addEventListener("click", () => {
  journalDialog.showModal();
  void loadJournal(false);
});
for (const box of journalDialog.querySelectorAll("[data-level]")) box.addEventListener("change", () => loadJournal(false));
journalOlder.addEventListener("click", () => loadJournal(true));
$("#journal-copy").addEventListener("click", async () => {
  const text = [...journalLines.querySelectorAll(".chat-line")].map((line) => line.dataset.level + " " + line.textContent).join("\n");
  try {
    await navigator.clipboard.writeText(text);
    showToast("Записи журнала скопированы");
  } catch {
    const range = document.createRange();
    range.selectNodeContents(journalLines);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    showToast("Текст выделен: нажми Ctrl+C");
  }
});
$("#journal-folder").addEventListener("click", () => invoke("open_log_folder").catch((error) => showToast(String(error), "error")));
$("#journal-export").addEventListener("click", () => { journalDialog.close(); openReport(); });

const reportDialog = $("#report-dialog");
const reportSave = $("#report-save");
const reportReveal = $("#report-reveal");
const reportLead = $("#report-lead");
let reportPath = null;
async function openReport() {
  reportPath = null;
  reportReveal.hidden = true;
  reportSave.disabled = false;
  showError($("#report-error"));
  reportLead.textContent = "Архив сохраняется только на этом компьютере, в выбранную папку. Ничего не отправляется автоматически.";
  try {
    const contents = await invoke("report_contents");
    $("#report-contents").replaceChildren(...contents.map((item) => {
      const li = document.createElement("li");
      const name = document.createElement("code");
      name.textContent = item.name;
      const text = document.createElement("span");
      text.textContent = item.description;
      li.append(name, text);
      return li;
    }));
  } catch { /* the list is informative only */ }
  reportDialog.showModal();
}
$("#open-report").addEventListener("click", openReport);
function localStamp() {
  const now = new Date();
  const pad = (value) => String(value).padStart(2, "0");
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}_${pad(now.getHours())}-${pad(now.getMinutes())}-${pad(now.getSeconds())}`;
}
reportSave.addEventListener("click", async () => {
  if (reportSave.disabled) return;
  reportSave.disabled = true;
  showError($("#report-error"));
  try {
    const path = await invoke("pick_report_path", { local: localStamp() });
    if (!path) return;
    reportLead.textContent = "Собираем архив…";
    const saved = await invoke("export_report", { path });
    reportPath = saved.path;
    reportLead.textContent = `Отчёт сохранён: ${fileName(saved.path)} (${Math.max(1, Math.round(saved.bytes / 1024))} КБ, файлов: ${saved.files.length}).`;
    reportReveal.hidden = false;
    showToast("Диагностический отчёт сохранён");
  } catch (error) {
    reportLead.textContent = "Отчёт не сохранён.";
    showError($("#report-error"), String(error));
  } finally {
    reportSave.disabled = false;
    void refreshDiagnostics();
  }
});
reportReveal.addEventListener("click", () => reportPath && invoke("reveal_file", { path: reportPath }).catch((error) => showError($("#report-error"), String(error))));

audioApi?.onEvent((event, detail) => {
  if (event === "error") logEvent("WARN", "media", "audio.error", detail);
  else if (event === "blocked") logEvent("INFO", "media", "audio.autoplay", "звук начнётся после первого щелчка");
});

// ---------- Start ----------
window.WowDropdown?.enhanceAll();
document.documentElement.dataset.motion = settings.motion === false ? "off" : "on";
applyTheme(settings.theme || "wow-v2", { intro: true });
if (settings.format && formatInfo[settings.format]) formatSelect.value = settings.format;
fillQuality();
captions.checked = settings.captions ?? true;
if (settings.language) $("#language").value = settings.language;
$("#speech").checked = settings.speech ?? true;
syncCaptions();
trackQueue();
syncInstagram();
refreshSelects();
musicToggle.checked = settings.music ?? true;
audioApi?.init(musicToggle.checked);
// Talking Head intro plays once per launch, never on later UI updates.
setTimeout(() => { delete document.documentElement.dataset.intro; }, 2000);
void refreshDiagnostics();

if (settings.folder) {
  setFolder(settings.folder);
} else {
  invoke("download_folder").then((path) => {
    if (path && !saveFolder) setFolder(path);
  }).catch((error) => showError(folderError, String(error)));
}

// Start: what is missing is installed (in its newest version) behind the setup window; then, without
// blocking downloads, every component is checked for updates on its official page (0.9.0).
invoke("component_presence").then(async (presence) => {
  const missing = presence.filter((item) => !item.present);
  if (missing.length) {
    logEvent("INFO", "components", "setup.start", "первичная подготовка: " + missing.map((item) => item.name).join(", "));
    await openSetup(null);
  }
}).catch(() => {}).finally(() => {
  void checkComponents(false).then(() => {
    if (!componentsReady && !updateDialog.open && !setupDialog.open) updateDialog.showModal();
    else if (componentsReady) void checkComponents(true, { background: true });
  });
});
