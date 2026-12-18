"use strict";
// Little Alexey UI tests: fills a copy of the window with the states that tests/ui/ui_test.py checks.
// Uses app.js's own functions (globals of a classic script). Injected only into the test copy.
(() => {
  const params = () => Object.fromEntries(location.hash.replace(/^#/, "").split("&").filter(Boolean).map((p) => p.split("=").map(decodeURIComponent)));
  const req = (kind = "video", format = "mp4") => ({ url: "https://example.invalid/demo", directory: "C:\\Demo", output: kind === "audio" ? { kind, format } : { kind, container: format }, captions: null });

  function finish(job, state, status, details) {
    job.task.dataset.state = state;
    job.status.textContent = status;
    job.details.textContent = details;
    job.details.hidden = false;
    job.bar.hidden = true;
    job.task.dataset.finished = "true";
    setTaskAction(job, null);
    if (state === "error") job.details.classList.add("task-error");
  }

  function queue() {
    const done = createTask(window.__laLongName + ".mp4", "youtube", req());
    finish(done, "done", "Готово", " · 2160p · субтитры .srt");
    const warn = createTask("Интервью без звука.mkv", "vkvideo", req("video", "mkv"));
    finish(warn, "warning", "Готово с предупреждением", " · 720p · звук не найден");
    const err = createTask("Instagram · элемент 3 из 4", "instagram", req());
    finish(err, "error", "Ошибка", " · Instagram не отдал публикацию без входа в аккаунт: она закрыта, удалена или Instagram временно ограничил анонимные запросы.");
    const aud = createTask("Подкаст — выпуск 42", "youtube", req("audio", "mp3"));
    showProgress(aud, "recognizing", null);
    const conv = createTask("Ночной Токио, прогулка", "pinterest", req());
    showProgress(conv, "converting", 72);
    const off = createTask("Лекция: история радио, 3 часа", "youtube", req());
    finishCancelled(off, false);
    const dl = createTask("Как собрать походный рюкзак: полный гайд и чек-лист", "youtube", req());
    showProgress(dl, "downloading", 46);
    const wait = createTask("Ожидает очереди: обзор фонарей", "vkvideo", req());
    void wait;
    trackQueue();
    setTimeout(() => celebrate(done, { file: "Северное сияние над Исландией.mp4", kind: "video" }), 200);
  }

  function errors() {
    queue();
    document.querySelector("#video-url").value = "https://example.com/not-a-video";
    showUrlError("Нужна ссылка YouTube, Instagram, Pinterest или VK Видео.");
    showError(document.querySelector("#folder-error"), "Нет доступа к папке сохранения. Выбери другую папку.");
    setTimeout(() => showToast("Не удалось скопировать текст публикации", "error"), 150);
  }

  // Live queue: three slow downloads through the real queue; the × of each card really cancels it
  // (the stand-in engine stops the task like the real one). Nothing is downloaded.
  function live() {
    window.__laSlow = true;
    for (const [title, icon] of [["Длинное видео: 2 часа", "youtube"], ["Клип из VK Видео", "vkvideo"], ["Pinterest: видео-пин", "pinterest"]]) {
      enqueue(createTask(title, icon, req()));
    }
  }

  // Every state of the controls, built from the application's own classes, so the active theme's
  // stylesheet draws it exactly as in the window.
  function controls() {
    const dialog = document.createElement("dialog");
    dialog.className = "wow-dialog wide";
    dialog.id = "controls-dialog";
    dialog.innerHTML = `
      <h2 class="dialog-title"><span>Состояния контролов</span></h2>
      <div class="states-grid">
        <section><h3 class="label">Кнопки</h3>
          <div class="states-row"><button class="wow-button"><span>Обычная</span></button><button class="wow-button" disabled><span>Недоступна</span></button><button class="wow-button small"><span>Малая</span></button><button class="wow-button tiny"><span>Мини</span></button></div>
          <div class="states-row"><button class="wow-button primary"><span class="glyph" data-icon="download" aria-hidden="true"></span><span>Скачать видео</span></button><button class="wow-button primary" disabled><span class="glyph" data-icon="download" aria-hidden="true"></span><span>Скачать видео</span></button></div>
          <div class="states-row"><button class="dialog-button"><span>Диалог</span></button><button class="dialog-button" disabled><span>Недоступна</span></button><button class="square-button" aria-label="Настройки"><svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="2.2"/></svg></button><button class="icon-art" data-icon="themes" aria-label="Тема"></button><button class="icon-art" data-icon="themes" aria-expanded="true" aria-label="Тема открыта"></button></div>
        </section>
        <section><h3 class="label">Флажки и переключатели</h3>
          <div class="states-row"><label class="check-row"><input class="wow-check" type="checkbox" checked><span>Включено</span></label><label class="check-row"><input class="wow-check" type="checkbox"><span>Выключено</span></label><label class="check-row"><input class="wow-check" type="checkbox" checked disabled><span>Недоступно</span></label></div>
          <div class="states-row"><label class="radio"><input type="radio" name="st" checked><span>Выбрано</span></label><label class="radio"><input type="radio" name="st"><span>Не выбрано</span></label><label class="radio"><input type="radio" disabled><span>Недоступно</span></label></div>
          <div class="states-row"><span class="format"><span>MP4</span></span><span class="count"><span>12</span></span><span class="status-label" data-state="ok">● Готово</span><span class="status-label" data-state="warning">● Предупреждение</span><span class="status-label" data-state="error">● Ошибка</span></div>
        </section>
        <section><h3 class="label">Поле и список</h3>
          <div class="url-box"><span class="glyph" data-icon="link" aria-hidden="true"></span><input value="https://www.youtube.com/watch?v=demo" aria-label="Ссылка"></div>
          <div class="url-box" style="margin-top:6px"><span class="glyph" data-icon="link" aria-hidden="true"></span><input value="https://example.com/not-a-video" aria-invalid="true" aria-label="Ошибка"></div>
          <ul class="menu" style="position:static;margin-top:6px"><li class="dropdown-group">Видео</li><li class="menu-item" aria-selected="true">MP4</li><li class="menu-item" data-active="true">MKV — наведение</li><li class="menu-item" aria-disabled="true">MOV — недоступно</li></ul>
        </section>
        <section><h3 class="label">Задачи</h3><ul class="tasks" id="states-tasks"></ul></section>
      </div>
      <form method="dialog" class="dialog-actions"><button class="dialog-button" type="submit"><span>Закрыть</span></button></form>`;
    // Layout of the gallery only (positions and gaps); every colour and line comes from the theme.
    const layout = document.createElement("style");
    layout.textContent = "#controls-dialog{width:min(860px,calc(100vw - 40px))}.states-grid{display:grid;grid-template-columns:1fr 1fr;gap:12px 18px}.states-grid section{display:grid;gap:7px;align-content:start}.states-row{display:flex;flex-wrap:wrap;gap:8px;align-items:center}#states-tasks{max-height:none}";
    document.head.append(layout);
    document.body.append(dialog);
    const list = dialog.querySelector("#states-tasks");
    const add = (title, icon, setup) => { const job = createTask(title, icon, req()); list.append(job.task); setup(job); };
    add("В очереди", "youtube", () => {});
    add("Скачивание", "youtube", (job) => showProgress(job, "downloading", 58));
    add("Распознавание речи", "audio", (job) => showProgress(job, "recognizing", null));
    add("Отмена…", "vkvideo", (job) => { showProgress(job, "downloading", 30); job.task.dataset.cancelling = "true"; job.status.textContent = "Отмена…"; job.action.disabled = true; });
    add("Отменено", "pinterest", (job) => finishCancelled(job, false));
    add("Готово", "instagram", (job) => finish(job, "done", "Готово", " · 1080p · H.264 + AAC"));
    add("Ошибка", "youtube", (job) => finish(job, "error", "Ошибка", " · Видео недоступно."));
    trackQueue();
    dialog.showModal();
  }

  function apply() {
    const p = params();
    delete document.documentElement.dataset.intro;
    if (p.motion !== "on") document.documentElement.dataset.motion = "off";
    if (p.folder === "long") {
      window.__laFolder = "D:\\Очень длинная папка пользователя\\Видео с YouTube и Instagram\\2026\\Декабрь\\Проект «Северное сияние» — исходники и черновики\\Финал";
      document.querySelector("#folder-button")?.click();
    }
    const video = document.querySelector("#video-url");
    if (video && !video.value) { video.value = "https://www.youtube.com/watch?v=dQw4w9WgXcQ"; video.dispatchEvent(new Event("input")); }
    const s = p.scenario || "main";
    if (s === "queue") queue();
    else if (s === "errors") errors();
    else if (s === "dropdown") setTimeout(() => document.querySelector(".field .dropdown-button")?.click(), 100);
    else if (s === "dialog") {
      showComponents({ ready: true, model_installed: false, items: [
        { name: "yt-dlp", status: "updated", previous: "2026.11.02", version: "2026.12.12" },
        { name: "ffmpeg", status: "current", version: "n9.1-36-g6a99270c64-20261215" },
        { name: "deno", status: "warning", version: "2.9.9", message: "Новая версия не прошла проверку — используется предыдущая." },
        { name: "whisper", status: "missing", version: null, message: "Не удалось скачать: нет соединения." },
      ] }, true);
      document.querySelector("#update-dialog").showModal();
    } else if (s === "playlist") openPlaylist("https://www.youtube.com/playlist?list=demo");
    else if (s === "carousel") {
      video.value = p.img ? "https://www.instagram.com/petertarka/p/Dg7o2IxFV72/?img_index=4" : "https://www.instagram.com/petertarka/p/Dg7o2IxFV72/";
      video.dispatchEvent(new Event("input"));
      document.querySelector("#download-form").requestSubmit();
    } else if (s === "journal") document.querySelector("#open-journal").click();
    else if (s === "advanced") setTimeout(() => document.querySelector("#advanced-button").click(), 100);
    else if (s === "theme") setTimeout(() => document.querySelector("#theme-button").click(), 100);
    else if (s === "live") live();
    else if (s === "controls") controls();
    document.documentElement.dataset.scenarioReady = "true";
  }

  window.addEventListener("load", () => setTimeout(apply, 200));
})();
