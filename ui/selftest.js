"use strict";
// «Проверить приложение» (0.9.0): one button runs every check that can be done objectively, with
// the ordinary commands of the app (real downloads into a private temporary folder, FFprobe on the
// files, Whisper on a short clip, the real queue with cancel and retry, themes, sound, settings,
// resources) and saves a support archive with the results. The user's downloads, files and
// settings are not touched: settings are saved before and restored after. Sound is only checked
// for being started by the program, not for how it sounds.
(() => {
  const dialog = document.querySelector("#selftest-dialog");
  if (!dialog) return;
  const $id = (id) => document.getElementById(id);
  const bar = $id("selftest-bar");
  const current = $id("selftest-current");
  const list = $id("selftest-results");
  const summary = $id("selftest-summary");
  const stopButton = $id("selftest-stop");
  const openButton = $id("selftest-open");
  const againButton = $id("selftest-again");
  const closeButton = $id("selftest-close");

  const STATES = { PASS: "ready", FAIL: "error", BLOCKED: "error", "NOT TESTED": "waiting", UNSUPPORTED: "waiting" };
  const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  let running = false;
  let stopped = false;
  let currentTask = null;
  let archive = null;
  let nextTask = 900001;

  class Skip extends Error {
    constructor(status, message) { super(message); this.status = status; }
  }
  const blocked = (message) => new Skip("BLOCKED", message);
  const unsupported = (message) => new Skip("UNSUPPORTED", message);

  function withTimeout(promise, ms, what) {
    let timer;
    return Promise.race([
      promise.finally(() => clearTimeout(timer)),
      new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`${what}: нет ответа за ${Math.round(ms / 1000)} с`)), ms); }),
    ]);
  }

  /** Network errors of a site are BLOCKED (the site or the connection), not a defect of the app. */
  function networkProblem(text) {
    return /(DNS|соединени|сеть|сети|timeout|тайм|недоступ|HTTP 4(03|29)|HTTP 5\d\d|прокси|Proxy|интернет|Unable to download|getaddrinfo|временно)/i.test(text);
  }

  // ---------- Building blocks ----------
  const video = (quality = null) => ({ kind: "video", container: "mp4", quality, limit: "strict", hdr: false });

  async function download(ctx, url, output, extra = {}) {
    if (stopped) throw new Skip("NOT TESTED", "проверка остановлена");
    const task = nextTask++;
    currentTask = task;
    const progress = new Channel();
    try {
      const saved = await withTimeout(
        invoke("download_video", { request: { url, directory: ctx.folder, output, captions: null, ...extra }, task, progress }),
        300000, "загрузка");
      return saved;
    } catch (error) {
      const text = String(error);
      if (stopped) throw new Skip("NOT TESTED", "проверка остановлена");
      if (networkProblem(text)) throw blocked(text);
      throw new Error(text);
    } finally {
      currentTask = null;
      progress.onmessage = () => {};
    }
  }

  async function probe(file) {
    return invoke("selftest_probe", { file });
  }

  /** Downloads and checks the file with FFprobe: video (and sound when the source has it). */
  async function downloadVideo(ctx, url, { needAudio = true, minClass = 1, item = null, quality = null } = {}) {
    const extra = item != null ? { item } : {};
    const saved = await download(ctx, url, video(quality), extra);
    const facts = await probe(saved.file);
    const problems = [];
    if (!facts.probe.hasVideo) problems.push("в файле нет видео");
    if (needAudio && !facts.probe.hasAudio) problems.push("в файле нет звука");
    if ((facts.probe.class || 0) < minClass) problems.push(`кадр ${facts.probe.class}p ниже ${minClass}p`);
    const text = `${(facts.bytes / 1048576).toFixed(1)} МБ · ${facts.summary}`;
    if (problems.length) throw new Error(problems.join("; ") + " — " + text);
    return text;
  }

  function settingsSnapshot() {
    try { return localStorage.getItem(SETTINGS_KEY); } catch { return null; }
  }

  function setMusic(on) {
    if (musicToggle.checked === on) return;
    musicToggle.checked = on;
    musicToggle.dispatchEvent(new Event("change"));
  }

  function waitFor(check, ms, what) {
    return withTimeout((async () => {
      for (;;) {
        const value = check();
        if (value) return value;
        await delay(150);
      }
    })(), ms, what);
  }

  // ---------- The checks ----------
  const checks = [
    { group: "Компоненты", title: "Целостность и запуск компонентов", timeout: 180000, run: async () => {
      const items = await invoke("selftest_integrity");
      const failed = items.filter((item) => item.status !== "PASS");
      const text = items.map((item) => `${componentNames[item.name] || item.name} ${item.version || "—"}: ${item.details}`).join("; ");
      if (failed.length) throw new Error(text);
      return text;
    } },
    { group: "Ресурсы", title: "Память, CPU и процессы (начало)", timeout: 20000, run: async (ctx) => {
      const snap = await invoke("selftest_snapshot");
      if (!snap) throw unsupported("показатели доступны только в Windows");
      ctx.firstSnapshot = snap;
      return `Working Set ${snap.workingSetMb} МБ, Private ${snap.privateMb} МБ, CPU ${snap.cpuPercent} %, процессов ${snap.processes}`;
    } },
    { group: "YouTube", title: "Обычное видео: скачивание и FFprobe", run: (ctx) => downloadVideo(ctx, "https://www.youtube.com/watch?v=jNQXAC9IVRw", { minClass: 240 }) },
    { group: "YouTube", title: "Shorts: скачивание и FFprobe", run: (ctx) => downloadVideo(ctx, "https://www.youtube.com/shorts/tPEE9ZwTmy0") },
    { group: "YouTube", title: "Плейлист: список видео", timeout: 120000, run: async () => {
      const playlist = await invoke("inspect_playlist", { url: "https://www.youtube.com/playlist?list=PLBCF2DAC6FFB574DE" }).catch((error) => {
        if (networkProblem(String(error))) throw blocked(String(error));
        throw error;
      });
      if (!(playlist.count >= 2)) throw new Error(`в списке ${playlist.count} видео`);
      return `«${playlist.title}»: видео ${playlist.count}`;
    } },
    { group: "YouTube", title: "Несуществующее видео: понятная ошибка", run: async (ctx) => {
      try {
        await download(ctx, "https://www.youtube.com/watch?v=aaaaaaaaaaa", video());
      } catch (error) {
        if (error instanceof Skip && error.status === "NOT TESTED") throw error;
        return "ожидаемая ошибка: " + String(error.message || error).slice(0, 140);
      }
      throw new Error("загрузка несуществующего видео не сообщила об ошибке");
    } },
    { group: "Instagram", title: "Reel: скачивание и FFprobe", run: (ctx) => downloadVideo(ctx, "https://www.instagram.com/reel/Chunk8-jurw/", { needAudio: false }) },
    { group: "Instagram", title: "Карусель: состав и выбор по img_index", timeout: 120000, run: async () => {
      const post = await invoke("inspect_post", { url: "https://www.instagram.com/p/Dg7o2IxFV72/?img_index=2" }).catch((error) => {
        if (networkProblem(String(error))) throw blocked(String(error));
        throw error;
      });
      if (!post) throw new Error("публикация не распознана как карусель");
      const videos = post.videos ?? post.count;
      if (!(videos >= 2)) throw new Error(`видео в карусели: ${videos}`);
      const second = post.entries.find((entry) => entry.index === 2);
      if (post.preferred !== 2 || !second || second.photo) throw new Error(`img_index=2 указал на ${post.preferred}, элемент 2: ${second ? (second.photo ? "фото" : "видео") : "нет"}`);
      return `элементов ${post.count}, видео ${videos}; img_index=2 → видео`;
    } },
    { group: "Pinterest", title: "Видеопин: скачивание и FFprobe", run: (ctx) => downloadVideo(ctx, "https://www.pinterest.com/pin/1084663891475263837/") },
    { group: "Pinterest", title: "Карусель (известный проблемный пин): все видео и качество", timeout: 600000, run: async (ctx) => {
      const post = await invoke("inspect_post", { url: "https://ru.pinterest.com/pin/373939575332263872/" }).catch((error) => {
        if (networkProblem(String(error))) throw blocked(String(error));
        throw error;
      });
      if (!post) throw new Error("пин не распознан как карусель");
      const videos = post.videos ?? post.count;
      if (!(videos >= 2)) throw new Error(`видео в карусели: ${videos}`);
      // Every video of the carousel is downloaded and checked, not only the first one.
      const items = post.entries.filter((entry) => entry.available && !entry.photo);
      if (!items.length) throw new Error("в карусели нет доступных видео");
      const results = [];
      for (const [position, entry] of items.entries()) {
        const text = await downloadVideo(ctx, "https://ru.pinterest.com/pin/373939575332263872/",
          position === 0 ? { item: entry.index, minClass: 300 } : { item: entry.index, needAudio: false });
        results.push(`№${entry.index}: ${text}`);
      }
      return `видео ${videos}, скачано и проверено ${results.length}; ` + results.join("; ");
    } },
    { group: "VK Видео", title: "Видео vkvideo.ru: сведения", timeout: 120000, run: async () => {
      const post = await invoke("inspect_post", { url: "https://vkvideo.ru/video-18403220_456239696" }).catch((error) => {
        if (networkProblem(String(error))) throw blocked(String(error));
        throw error;
      });
      if (post && (post.videos ?? post.count) === 0) throw new Error("видео не найдено");
      return post ? `видео: ${post.videos ?? post.count}` : "одиночное видео";
    } },
    { group: "VK Видео", title: "Клип: скачивание и FFprobe", run: (ctx) => downloadVideo(ctx, "https://vk.com/clip30014565_456240946", { quality: 480, needAudio: false }) },
    { group: "Конвертация", title: "Аудио MP3 (перекодирование FFmpeg)", run: async (ctx) => {
      const saved = await download(ctx, "https://www.youtube.com/watch?v=jNQXAC9IVRw", { kind: "audio", format: "mp3", bitrate: 128 });
      const facts = await probe(saved.file);
      if (facts.probe.hasVideo || !/MP3/i.test(facts.probe.audioCodec || "")) throw new Error("ожидался MP3: " + facts.summary);
      ctx.speechFile = saved.file;
      return facts.summary;
    } },
    { group: "Конвертация", title: "Видео MOV (H.264 и AAC)", run: async (ctx) => {
      const saved = await download(ctx, "https://www.youtube.com/watch?v=jNQXAC9IVRw", { kind: "video", container: "mov", quality: null, limit: "strict", hdr: false });
      const facts = await probe(saved.file);
      if (!/H\.264/.test(facts.probe.videoCodec || "") || facts.probe.container !== "MOV") throw new Error("ожидался MOV с H.264: " + facts.summary);
      return facts.summary;
    } },
    { group: "Распознавание речи", title: "Whisper на коротком отрывке", timeout: 420000, run: async (ctx) => {
      if (!ctx.speechFile) throw new Skip("NOT TESTED", "нет тестового аудио (проверка MP3 не прошла)");
      const srt = await withTimeout(invoke("selftest_recognize", { file: ctx.speechFile }), 400000, "распознавание");
      if (!srt) throw new Error("Whisper не нашёл речи");
      const text = await invoke("selftest_read", { file: srt });
      const words = text.split("\n").filter((line) => /[A-Za-zА-Яа-я]{3}/.test(line) && !line.includes("-->"));
      if (!words.length) throw new Error("в субтитрах нет слов");
      return `строк текста: ${words.length}; «${words[0].trim().slice(0, 60)}»`;
    } },
    { group: "Очередь", title: "Пакет ссылок, отмена активной и ожидающей задачи, повтор", timeout: 360000, run: async (ctx) => {
      // The real queue of the window, with test tasks that go to the check's folder.
      const before = new Set([...document.querySelectorAll("#tasks .task")].map((task) => task.dataset.task));
      const links = parseLinks("https://www.youtube.com/watch?v=YE7VzlLtp-4\nhttps://www.youtube.com/watch?v=jNQXAC9IVRw https://www.youtube.com/watch?v=jNQXAC9IVRw");
      if (links.length !== 2) throw new Error("разбор пакета ссылок: " + links.length);
      for (const [index, url] of links.entries()) {
        enqueue(createTask(index === 0 ? "Проверка: длинное видео" : "Проверка: короткое видео", "youtube", { url, directory: ctx.folder, output: video(360), captions: null }));
      }
      const ours = () => [...document.querySelectorAll("#tasks .task")].filter((task) => !before.has(task.dataset.task)).sort((a, b) => Number(a.dataset.task) - Number(b.dataset.task));
      const [long, short] = await waitFor(() => (ours().length === 2 ? ours() : null), 5000, "задачи в очереди");
      try {
        await waitFor(() => long.dataset.state === "active" && /Скачивание/.test(long.textContent), 120000, "начало скачивания");
        short.querySelector(".task-action").click();                       // the waiting one
        await waitFor(() => short.dataset.state === "cancelled", 10000, "отмена ожидающей");
        long.querySelector(".task-action").click();                        // the active one
        await waitFor(() => long.dataset.state === "cancelled", 30000, "отмена активной");
        await delay(2500);
        const snap = await invoke("selftest_snapshot");
        const leftovers = (await invoke("selftest_files", { directory: ctx.folder })).filter(([name]) => /\.part$|\.ytdl$|^\.little-alexey/i.test(name));
        if (snap && snap.toolProcesses > 0) throw new Error(`после отмены осталось процессов загрузки: ${snap.toolProcesses}`);
        if (leftovers.length) throw new Error("после отмены остались временные файлы: " + leftovers.map(([name]) => name).join(", "));
        short.querySelector(".task-action").click();                       // retry
        await waitFor(() => ["done", "warning"].includes(short.dataset.state), 180000, "повтор");
        return "пакет из 2 ссылок (дубликат отброшен); отменены ожидающая и активная задачи, процессов и временных файлов не осталось; повтор выполнен";
      } finally {
        for (const task of ours()) {
          if (task.dataset.state === "active" || task.dataset.state === "queued") task.querySelector(".task-action")?.click();
        }
        await delay(500);
        for (const task of ours()) task.remove();
        trackQueue();
      }
    } },
    { group: "Темы", title: "Переключение Classic и Survival", timeout: 20000, run: async () => {
      const results = [];
      for (const id of ["survival", "wow-v2"]) {
        applyTheme(id);
        await delay(700);
        const skin = document.querySelector(`link[data-skin][media="all"]`);
        const ok = document.documentElement.dataset.theme === id && window.LittleAlexeyAudio?.state().theme === id;
        if (!ok) throw new Error(`тема ${id}: окно ${document.documentElement.dataset.theme}, звук ${window.LittleAlexeyAudio?.state().theme}`);
        results.push(`${id === "survival" ? "Survival" : "Classic"} (${skin ? skin.getAttribute("href").split("/").pop() : "стиль"})`);
      }
      return "переключено: " + results.join(", ");
    } },
    { group: "Звук", title: "Музыка, голос аватара и звук завершения", timeout: 30000, run: async () => {
      const audio = window.LittleAlexeyAudio;
      if (!audio) throw unsupported("звуковая система недоступна");
      const events = [];
      audio.onEvent((event, detail) => events.push([event, detail]));
      setMusic(true);
      const playing = await waitFor(() => audio.state().music.playing && audio.state(), 8000, "запуск музыки").catch(() => null);
      audio.playVoice();
      await delay(1200);
      audio.questComplete(990000 + Math.floor(Math.random() * 9999));
      await delay(1200);
      const voice = events.some(([event]) => event === "voice");
      const sfx = events.some(([event]) => event === "sfx" || event === "sfx-skipped");
      const errors = events.filter(([event]) => event === "error").map(([, detail]) => detail);
      const problems = [];
      if (!playing) problems.push("музыка не запустилась" + (audio.state().context !== "running" ? ` (AudioContext: ${audio.state().context})` : ""));
      if (!voice) problems.push("реплика не прозвучала");
      if (!sfx) problems.push("звук завершения не запущен");
      if (errors.length) problems.push("ошибки: " + errors.join("; "));
      if (problems.length) throw new Error(problems.join("; "));
      const mem = playing.memory || {};
      return `музыка (плееров ${mem.decks ?? "?"}, распаковано ${((mem.decodedBytes || 0) / 1048576).toFixed(1)} МБ), реплика и звук завершения запущены программой; качество звучания на слух не оценивается`;
    } },
    { group: "Настройки", title: "Сохранение настроек", timeout: 5000, run: async () => {
      const marker = "selftest-" + Date.now();
      settings.selftestMarker = marker;
      saveSettings();
      const stored = JSON.parse(localStorage.getItem(SETTINGS_KEY) || "{}");
      delete settings.selftestMarker;
      saveSettings();
      if (stored.selftestMarker !== marker) throw new Error("настройки не записались в хранилище WebView2");
      return "запись и чтение настроек работают; перезапуск приложения проверяется вручную";
    } },
    { group: "Ресурсы", title: "Память, CPU и процессы (конец)", timeout: 20000, run: async (ctx) => {
      const snap = await invoke("selftest_snapshot");
      if (!snap) throw unsupported("показатели доступны только в Windows");
      const first = ctx.firstSnapshot;
      const growth = first ? ` (в начале: Private ${first.privateMb} МБ, процессов ${first.processes})` : "";
      if (snap.toolProcesses > 0) throw new Error(`после проверки работают процессы загрузки: ${snap.toolProcesses}`);
      return `Working Set ${snap.workingSetMb} МБ, Private ${snap.privateMb} МБ, CPU ${snap.cpuPercent} %, процессов ${snap.processes}${growth}`;
    } },
  ];

  // ---------- Window ----------
  function row(check) {
    const li = document.createElement("li");
    li.className = "setup-row selftest-row";
    li.dataset.state = "waiting";
    const state = document.createElement("span");
    state.className = "state";
    state.setAttribute("aria-hidden", "true");
    const title = document.createElement("strong");
    title.textContent = `${check.group}: ${check.title}`;
    const badge = document.createElement("span");
    badge.className = "size selftest-status";
    badge.textContent = "ожидает";
    const details = document.createElement("span");
    details.className = "status";
    li.append(state, title, badge, details);
    list.append(li);
    return { li, badge, details };
  }

  function setProgress(done, total) {
    const percent = Math.round((done / total) * 100);
    bar.style.setProperty("--p", String(percent));
    bar.setAttribute("aria-valuenow", String(percent));
    bar.querySelector(".bar-text").textContent = `${done} из ${total}`;
  }

  function report(results, started) {
    const counts = {};
    for (const result of results) counts[result.status] = (counts[result.status] || 0) + 1;
    const order = ["PASS", "FAIL", "BLOCKED", "NOT TESTED", "UNSUPPORTED"];
    const total = order.map((status) => `${status} ${counts[status] || 0}`).join(", ");
    const lines = [
      `Little Alexey ${window.__laVersion || ""} — встроенная проверка приложения`,
      `Начало: ${started.toLocaleString("ru-RU")}; длительность: ${Math.round((Date.now() - started) / 1000)} с`,
      `Итого: ${total}`,
      "",
      ...results.map((result) => `${result.status.padEnd(11)} ${result.group}: ${result.title} — ${result.details} (${(result.ms / 1000).toFixed(1)} с)`),
      "",
      "Звук проверяется по тому, что программа запустила воспроизведение; качество звучания на слух не оценивается.",
      "Не проверяются здесь: установка поверх предыдущей версии, перезапуск приложения и Windows, другие версии Windows, масштаб экрана.",
      "Тестовые файлы скачивались во временную папку и удалены; загрузки и файлы пользователя не затрагивались.",
    ];
    return { counts, total, text: lines.join("\n") };
  }

  async function run() {
    if (running) return;
    running = true;
    stopped = false;
    archive = null;
    list.replaceChildren();
    summary.textContent = "";
    openButton.hidden = true;
    againButton.hidden = true;
    stopButton.hidden = false;
    stopButton.disabled = false;
    closeButton.disabled = true;
    const rows = checks.map(row);
    const results = [];
    const started = new Date();
    const saved = { settings: settingsSnapshot(), theme: document.documentElement.dataset.theme, music: musicToggle.checked };
    const ctx = {};
    setProgress(0, checks.length);
    try {
      try {
        ctx.folder = await invoke("selftest_begin");
      } catch (error) {
        current.textContent = String(error);
        for (const [index, check] of checks.entries()) {
          results.push({ ...check, status: "NOT TESTED", details: String(error), ms: 0 });
          rows[index].badge.textContent = "NOT TESTED";
        }
        return;
      }
      for (const [index, check] of checks.entries()) {
        const view = rows[index];
        const t0 = Date.now();
        let status = "PASS";
        let details = "";
        if (stopped) {
          status = "NOT TESTED";
          details = "проверка остановлена";
        } else {
          current.textContent = `${check.group}: ${check.title}…`;
          view.li.dataset.state = "busy";
          view.badge.textContent = "идёт";
          view.li.scrollIntoView({ block: "nearest" });
          try {
            details = await withTimeout(Promise.resolve().then(() => check.run(ctx)), check.timeout || 300000, check.title);
          } catch (error) {
            status = error instanceof Skip ? error.status : "FAIL";
            details = String(error?.message || error);
            if (stopped && status === "FAIL") { status = "NOT TESTED"; details = "проверка остановлена"; }
          }
        }
        const ms = Date.now() - t0;
        results.push({ group: check.group, title: check.title, status, details, ms });
        view.li.dataset.state = STATES[status];
        view.badge.textContent = status;
        view.details.textContent = details;
        setProgress(index + 1, checks.length);
      }
    } finally {
      // The user's settings, theme and music are put back exactly as they were.
      try {
        if (saved.settings != null) localStorage.setItem(SETTINGS_KEY, saved.settings);
        Object.keys(settings).forEach((key) => delete settings[key]);
        Object.assign(settings, JSON.parse(saved.settings || "{}"));
        if (document.documentElement.dataset.theme !== saved.theme) applyTheme(saved.theme);
        setMusic(saved.music);
        if (saved.settings != null) localStorage.setItem(SETTINGS_KEY, saved.settings);
      } catch (error) {
        sendUiError("selftest restore: " + error);
      }
      const { counts, total, text } = report(results, started);
      current.textContent = stopped ? "Проверка остановлена." : "Проверка завершена.";
      summary.textContent = "Итого: " + total;
      summary.dataset.state = counts.FAIL ? "error" : "ok";
      try {
        archive = await invoke("selftest_finish", { local: localStamp(), text, json: JSON.stringify({ started: started.toISOString(), results }, null, 1) });
        openButton.hidden = false;
      } catch (error) {
        summary.textContent += ". Отчёт не сохранён: " + error;
      }
      running = false;
      stopButton.hidden = true;
      againButton.hidden = false;
      closeButton.disabled = false;
      logEvent(counts.FAIL ? "WARN" : "INFO", "selftest", "selftest.result", total);
    }
  }

  function localStamp() {
    const now = new Date();
    const pad = (value) => String(value).padStart(2, "0");
    return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}_${pad(now.getHours())}-${pad(now.getMinutes())}-${pad(now.getSeconds())}`;
  }

  stopButton.addEventListener("click", () => {
    stopped = true;
    stopButton.disabled = true;
    current.textContent = "Останавливаем…";
    if (currentTask != null) invoke("cancel_download", { task: currentTask }).catch(() => {});
  });
  openButton.addEventListener("click", () => {
    if (archive?.path) invoke("reveal_file", { path: archive.path }).catch((error) => { summary.textContent = String(error); });
  });
  againButton.addEventListener("click", () => void run());
  dialog.addEventListener("cancel", (event) => { if (running) event.preventDefault(); });

  window.LittleAlexeySelftest = { get running() { return running; } };

  document.querySelector("#open-selftest")?.addEventListener("click", () => {
    if (running) { dialog.showModal(); return; }
    if (document.querySelector('#tasks .task[data-state="active"], #tasks .task[data-state="queued"]')) {
      showToast("Дождись окончания загрузок: проверка использует ту же очередь.", "error");
      return;
    }
    dialog.showModal();
    void run();
  });
})();
