"use strict";
// Theme registry and switching (0.7.x).
//
// Every ready theme has its own complete stylesheet (layout + look) listed in index.html as
//   <link rel="stylesheet" href="…" data-skin="<id>" media="not all">
// Only the active theme's sheet applies (media="all"); the others are loaded but switched off
// ("not all"), so no rule of one theme can leak into another and switching is instant.
// themes/themes.css is shared: it holds only the small previews of the theme menu.
//
// Adding a theme: its stylesheet and resources in ui/themes/<id>/, a <link data-skin> in index.html,
// an entry here with ready: true. A placeholder (ready: false) shows a disabled card.
// Ids are stored in the settings and must never change: "wow-v2" is the theme shown as «Classic».
//
// This file is loaded without defer, before <body>, so the saved theme applies before the first
// paint (no flash of Classic when Survival was chosen).
window.LittleAlexeyThemes = Object.freeze([
  { id: "wow-v2", name: "Classic", ready: true, note: "Основное оформление" },
  { id: "survival", name: "Survival", ready: true, note: "Утилитарный интерфейс" },
  { id: "theme-03", name: "Тема 03", ready: false, status: "В разработке" },
  { id: "theme-04", name: "Тема 04", ready: false, status: "В разработке" },
  { id: "theme-05", name: "Тема 05", ready: false, status: "В разработке" },
]);

window.LittleAlexeyApplyTheme = (wanted) => {
  const theme = window.LittleAlexeyThemes.find((item) => item.id === wanted && item.ready) || window.LittleAlexeyThemes[0];
  for (const link of document.querySelectorAll("link[data-skin]")) {
    link.media = link.dataset.skin === theme.id ? "all" : "not all";
  }
  document.documentElement.dataset.theme = theme.id;
  return theme.id;
};

(() => {
  let saved = null;
  try {
    saved = (JSON.parse(localStorage.getItem("little-alexey.settings")) || {}).theme;
  } catch { /* storage is optional; Classic is used */ }
  window.LittleAlexeyApplyTheme(saved || "wow-v2");
})();
