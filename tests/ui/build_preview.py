#!/usr/bin/env python3
"""Little Alexey — isolated interactive preview of the themes (0.7.x).

Builds a folder that shows the real window (a copy of ui/ with its own stylesheets, theme files and
icons) driven by the same stand-in bridge as the UI tests (tests/ui/tauri_stub.js): nothing is
downloaded, no file of the user is read or written, no setting of the installed app is touched.
The copy has no music files and the music is off.

    python tests/ui/build_preview.py <out-folder>

<out-folder>/index.html is the preview shell; the window itself is <out-folder>/app/index.html.
"""
import shutil
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import ui_test  # noqa: E402

SHELL = r"""<!DOCTYPE html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Little Alexey — превью тем Classic и Survival</title>
<meta name="claude:search" content="Interactive preview of the Little Alexey video downloader window in its two themes, Classic and the new utilitarian Survival theme. Switch theme, screen and animation, cancel downloads in a simulated queue and view every control state. Nothing is downloaded: the window runs on a safe stand-in.">
<style>
:root{color-scheme:dark;--bg:#0d0d0d;--ink:#e6e6e6;--soft:#9a9a9a;--line:#3a3a3a;--acc:#2fe02f}
@media (prefers-reduced-motion:reduce){*,*::before,*::after{animation:none!important;transition:none!important}}
*{box-sizing:border-box;min-width:0}
body{margin:0;background:var(--bg);color:var(--ink);font:14px/1.45 "Noto Sans","Segoe UI",Tahoma,sans-serif}
header{display:flex;flex-wrap:wrap;gap:8px 18px;align-items:center;padding:10px 16px;border-bottom:1px solid var(--line);background:linear-gradient(#2c2c2c,#1d1d1d)}
h1{margin:0;font-size:16px;font-weight:700}
.note{color:var(--soft);font-size:12.5px}
.bar{display:flex;flex-wrap:wrap;gap:6px 14px;align-items:center;padding:10px 16px;border-bottom:1px solid #222}
.group{display:flex;flex-wrap:wrap;gap:4px;align-items:center}
.group b{font-size:12px;color:var(--soft);font-weight:600;margin-right:4px}
button{font:inherit;font-size:12.5px;color:var(--ink);background:#181818;border:1px solid #555;padding:5px 10px;min-height:32px;cursor:pointer}
button:hover{border-color:#999}
button[aria-pressed=true]{background:#361c0d;border-color:#6b3f24;color:#fff}
button:focus-visible{outline:2px solid #ddd;outline-offset:1px}
main{padding:14px 16px 24px}
.stage{position:relative;width:100%;overflow:auto;border:1px solid var(--line);background:#000}
.frame{transform-origin:0 0}
iframe{display:block;width:1080px;height:730px;border:0;background:#000}
.tip{margin-top:10px;color:var(--soft);font-size:12.5px}
a{color:#9fd99f}
details{margin-top:12px}summary{cursor:pointer;color:var(--soft);font-size:13px;min-height:32px;display:flex;align-items:center}
</style>
</head>
<body>
<header>
  <h1>Little Alexey — превью тем</h1>
  <span class="note">Настоящее окно приложения на безопасной имитации: ничего не скачивается, файлы и настройки установленной версии не затрагиваются.</span>
</header>
<div class="bar">
  <div class="group" id="themes"><b>Тема</b></div>
  <div class="group" id="screens"><b>Экран</b></div>
  <div class="group" id="motion"><b>Анимации</b></div>
  <div class="group" id="zoom"><b>Масштаб</b></div>
</div>
<main>
  <div class="stage" id="stage"><div class="frame" id="frame"><iframe id="app" title="Окно Little Alexey"></iframe></div></div>
  <p class="tip" id="tip"></p>
  <details><summary>Запись эффектов Survival (включение темы, активная задача, отмена, завершение)</summary>
    <video src="survival_effects_demo.mp4" controls muted playsinline style="width:min(100%,1080px);margin-top:8px;border:1px solid #3a3a3a"></video>
  </details>
</main>
<script>
{
  const themes = [["survival", "Survival"], ["wow-v2", "Classic"]];
  const screens = [
    ["main", "Главное окно", "Пустая очередь."],
    ["live", "Отмена в действии", "Три загрузки идут по очереди. Нажми × у активной или ожидающей задачи, затем ↻ — повтор. Наведи на ×: красная подсветка."],
    ["queue", "Очередь", "Активные, готовые, с предупреждением, с ошибкой, отменённая и ожидающая задачи."],
    ["errors", "Ошибки", "Ошибки полей, ошибка в очереди и уведомление."],
    ["dropdown", "Список", "Открытый выпадающий список формата."],
    ["dialog", "Компоненты", "Диалог проверки компонентов."],
    ["playlist", "Плейлист", "Выбор видео из плейлиста."],
    ["carousel", "Карусель", "Публикация Instagram: фото пропущены, видео выбраны."],
    ["journal", "Журнал", "Журнал диагностики."],
    ["advanced", "Дополнительно", "Предел качества, HDR, плейлисты."],
    ["theme", "Темы и анимация", "Меню выбора темы. Переключи тему прямо в окне: в Survival проигрывается эффект включения."],
    ["controls", "Все состояния", "Кнопки, флажки, переключатели, поля, список и задачи во всех состояниях."],
  ];
  const zooms = [["fit", "По ширине"], ["1", "100 %"], ["1.25", "125 %"], ["1.5", "150 %"], ["2", "200 %"]];
  const state = { theme: "survival", screen: "main", motion: "on", zoom: "fit" };
  const app = document.getElementById("app"), frame = document.getElementById("frame"), stage = document.getElementById("stage"), tip = document.getElementById("tip");
  const group = (id, items, key) => {
    const box = document.getElementById(id);
    for (const [value, label] of items) {
      const b = document.createElement("button");
      b.type = "button"; b.textContent = label; b.dataset.value = value;
      b.addEventListener("click", () => { state[key] = value; render(key !== "zoom"); });
      box.append(b);
    }
  };
  group("themes", themes, "theme");
  group("screens", screens, "screen");
  group("motion", [["on", "Включены"], ["off", "Выключены"]], "motion");
  group("zoom", zooms, "zoom");
  const scale = () => {
    const z = state.zoom === "fit" ? Math.min(1, (stage.clientWidth - 2) / 1080) : Number(state.zoom);
    frame.style.transform = `scale(${z})`;
    frame.style.width = 1080 * z + "px";
    frame.style.height = 730 * z + "px";
  };
  const render = (reload) => {
    for (const b of document.querySelectorAll(".group button")) {
      const key = b.parentElement.id === "themes" ? "theme" : b.parentElement.id === "screens" ? "screen" : b.parentElement.id;
      b.setAttribute("aria-pressed", String(state[key] === b.dataset.value));
    }
    tip.textContent = screens.find((s) => s[0] === state.screen)[2];
    if (reload) app.src = `app/index.html?v=${Date.now()}#scenario=${state.screen}&theme=${state.theme}&motion=${state.motion}`;
    scale();
  };
  new ResizeObserver(scale).observe(stage);
  render(true);
}
</script>
</body>
</html>
"""


def build(out: Path) -> Path:
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    site = ui_test.prepare(out / "tmp")
    shutil.move(str(site), str(out / "app"))
    shutil.rmtree(out / "tmp")
    shutil.rmtree(out / "app" / "assets" / "audio" / "music", ignore_errors=True)   # music is off in the preview
    (out / "app" / "states.html").unlink(missing_ok=True)
    (out / "index.html").write_text(SHELL, encoding="utf-8")
    demo = HERE.parent.parent / "reports" / "0.7.x" / "survival" / "survival_effects_demo.mp4"
    if demo.is_file():
        shutil.copy(demo, out / demo.name)
    return out


if __name__ == "__main__":
    target = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE.parent.parent / "preview" / "themes"
    print(build(target))
