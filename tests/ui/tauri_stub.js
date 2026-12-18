"use strict";
// Little Alexey UI tests: a stand-in for the Tauri bridge. It is injected only into a temporary copy
// of ui/ by tests/ui/ui_test.py and never ships with the application. No network, files or sound.
(() => {
  const delay = (ms) => new Promise((r) => setTimeout(r, ms));
  class Channel { constructor() { this.onmessage = () => {}; } }
  const calls = (window.__laCalls = []);
  const items = [
    { name: "yt-dlp", status: "current", version: "2026.12.12" },
    { name: "ffmpeg", status: "current", version: "n9.1-36-g6a99270c64-20261215" },
    { name: "deno", status: "current", version: "2.9.9" },
    { name: "whisper", status: "current", version: "b5907" },
    { name: "model", status: "current", version: "ggml-base (60ed5bc3)" },
  ];
  const now = new Date();
  const log = [
    ["INFO", "app", "Сеанс начат"], ["INFO", "components", "Компоненты проверены"], ["WARN", "post", "post.inspect: site=Instagram; items=4; videos=2; photos=2"],
    ["INFO", "queue", "Задача создана"], ["ERROR", "download", "Публикация недоступна без входа в аккаунт"], ["INFO", "queue", "Готово"],
  ].map(([level, subsystem, text], i) => ({ level, subsystem, text, task: i > 2 ? i : null, time: new Date(now - (6 - i) * 60000).toISOString() }));
  let fileNo = 0;
  const running = new Map();
  const longName = "Очень длинное название видео с кириллицей, пробелами и символами — «кавычки», #теги, эмодзи 🎬 и 4K HDR 60fps таймлапс северного сияния над Исландией";
  window.__laLongName = longName;

  async function invoke(cmd, args = {}) {
    calls.push({ cmd, args: JSON.parse(JSON.stringify(args, (k, v) => (v instanceof Channel ? "[channel]" : v))) });
    switch (cmd) {
      case "component_presence":
        return items.map((x) => ({ name: x.name, present: true, essential: !["whisper", "model"].includes(x.name), downloadBytes: 0 }));
      case "check_components":
        for (const x of items.slice(0, 3)) { args.progress?.onmessage({ name: x.name, stage: "check" }); await delay(20); }
        return { ready: true, complete: true, model_installed: true, items };
      case "get_media_capabilities":
        return { audioFormats: ["mp3", "m4a", "opus", "wav", "flac", "ogg", "original"] };
      case "diagnostics_status":
        return { state: "recording", errors: 1, warnings: 1, session: now.toLocaleString("ru-RU") };
      case "download_folder":
      case "pick_folder":
        return window.__laFolder || "C:\\Users\\Demo\\Videos\\Little Alexey";
      case "read_log":
        return { entries: log.slice().reverse(), hasMore: false, matched: log.length };
      case "report_contents":
        return [{ name: "journal/*.log", description: "Журналы последних сеансов" }, { name: "system.txt", description: "Версия Windows, память, место на диске" }];
      case "inspect_playlist":
        await delay(80);
        return {
          title: "Демо-плейлист: путешествия", count: 6, totalDuration: 4380, videos: 4, truncated: false, preferred: null,
          entries: ["Исландия за 7 дней", "Норвегия: фьорды с дрона", longName, "Токио ночью", "Недоступное видео", "Повтор: Исландия"].map((title, i) => ({
            index: i + 1, id: "vid" + i, url: "https://www.youtube.com/watch?v=aaaaaaaaaa" + i, title, duration: 300 + i * 241, available: i !== 4, duplicateOf: i === 5 ? 1 : null, photo: false,
          })),
        };
      case "inspect_post": {
        // The engine's answer for an Instagram carousel [photo, video, photo, video] (see playlist.rs tests).
        const url = String(args.url || "");
        if (/pinterest\.com\/pin\/373939575332263872/.test(url)) {
          return { id: "373939575332263872", title: "Pin", count: 2, videos: 2, totalDuration: 20, preferred: null, truncated: false,
            entries: [1, 2].map((index) => ({ index, id: String(index), url: null, title: "Видео " + index, duration: 10, available: true, duplicateOf: null, photo: false })) };
        }
        if (!/instagram\.com/.test(url)) return null;
        const preferred = (url.match(/img_index=([24])/) || [])[1] ? Number(url.match(/img_index=([24])/)[1]) : null;
        return {
          id: "Dg7o2IxFV72", title: "Post by petertarka", count: 4, videos: 2, totalDuration: 18.5, preferred, truncated: false,
          entries: [
            { index: 1, id: "1", url: null, title: "Фото", duration: null, available: false, duplicateOf: null, photo: true },
            { index: 2, id: "2", url: null, title: "Video by petertarka", duration: 11.5, available: true, duplicateOf: null, photo: false },
            { index: 3, id: "3", url: null, title: "Фото", duration: null, available: false, duplicateOf: null, photo: true },
            { index: 4, id: "4", url: null, title: "Video by petertarka", duration: 7, available: true, duplicateOf: null, photo: false },
          ],
        };
      }
      case "ensure_component":
        return { version: "1.7.2" };
      case "download_video": {
        // Like the engine: a task can be cancelled while it runs (cancel_download); a cancel
        // that comes after the end changes nothing. window.__laSlow makes the download long.
        const ch = args.progress;
        const task = args.task;
        running.set(task, { cancelled: false });
        try {
          if (/aaaaaaaaaaa/.test(args.request?.url || "")) { await delay(100); throw "Видео недоступно."; }
          ch?.onmessage({ stage: "connecting", percent: null });
          await delay(200);
          const step = window.__laSlow ? 2 : 25;
          for (let p = 0; p <= 100; p += step) {
            if (running.get(task).cancelled) throw "Загрузка отменена.";
            ch?.onmessage({ stage: "downloading", percent: p });
            await delay(60);
          }
          if (running.get(task).cancelled) throw "Загрузка отменена.";
          fileNo++;
          const out = args.request?.output || {};
          const ext = out.kind === "audio" ? (out.format || "mp3") : (out.container || "mp4");
          return { saved: true, cancelled: false, file: `C:\\Users\\Demo\\Videos\\Little Alexey\\Демо-видео ${fileNo}.${ext}`, kind: out.kind || "video", quality: "1080p · H.264 · AAC", subtitle: null };
        } finally {
          running.delete(task);
        }
      }
      // 0.9.0 built-in check: plausible answers so the window's flow can be tested (no real checks here).
      case "app_update_check":
        await delay(100);
        if (window.__laUpdateError) throw window.__laUpdateError;
        return window.__laUpdate || { configured: false, available: false, current: "0.9.0", version: null, notes: null, date: null };
      case "app_update_install": {
        for (let downloaded = 0; downloaded <= 4; downloaded++) { args.progress?.onmessage({ downloaded: downloaded * 1048576, total: 4 * 1048576 }); await delay(80); }
        if (window.__laUpdateInstallError) throw window.__laUpdateInstallError;
        window.__laUpdateInstalled = true;
        return null;
      }
      case "selftest_begin":
        return "C:\\Users\\Demo\\AppData\\Local\\com.rhinozu.littlealexey\\selftest\\run-1";
      case "selftest_integrity":
        return ["yt-dlp", "ffmpeg", "deno", "whisper", "model"].map((name) => ({ name, version: "1.0", status: "PASS", details: "запускается" }));
      case "selftest_snapshot":
        await delay(50);
        return { cpuPercent: 0.6, workingSetMb: 460.2, privateMb: 241.5, processes: 8, toolProcesses: 0 };
      case "selftest_probe": {
        const file = String(args.file || "");
        if (/\.mp3$/i.test(file)) return { bytes: 300000, probe: { hasVideo: false, hasAudio: true, class: null, audioCodec: "MP3", container: "MP3" }, summary: "MP3 · 128 кбит/с" };
        if (/\.mov$/i.test(file)) return { bytes: 900000, probe: { hasVideo: true, hasAudio: true, class: 240, videoCodec: "H.264", audioCodec: "AAC", container: "MOV" }, summary: "240p · H.264 + AAC · MOV" };
        return { bytes: 1048576, probe: { hasVideo: true, hasAudio: true, class: 406, videoCodec: "H.264", audioCodec: "AAC", container: "MP4" }, summary: "406p · H.264 + AAC · MP4" };
      }
      case "selftest_files":
        return [];
      case "selftest_recognize":
        return "C:\\selftest\\speech.srt";
      case "selftest_read":
        return "1\n00:00:00,000 --> 00:00:02,000\nAll right, so here we are\n";
      case "selftest_finish":
        window.__laSelftestReport = args;
        return { path: "C:\\Users\\Demo\\AppData\\Local\\com.rhinozu.littlealexey\\selftest\\Little_Alexey_SelfTest_x.zip", files: ["summary.txt", "selftest_report.txt"], bytes: 4096 };
      case "selftest_abort":
        return null;
      case "cancel_download": {
        const entry = running.get(args.task);
        if (!entry) return "notRunning";
        if (entry.cancelled) return "already";
        entry.cancelled = true;
        return "stopping";
      }
      default:
        return null;
    }
  }
  const win = {
    maximized: false,
    onResized: async () => () => {},
    isMinimized: async () => false,
    isMaximized: async () => win.maximized,
    minimize: async () => { calls.push({ cmd: "window.minimize" }); },
    toggleMaximize: async () => { win.maximized = !win.maximized; calls.push({ cmd: "window.toggleMaximize" }); },
    close: async () => { calls.push({ cmd: "window.close" }); },
    startDragging: async () => { calls.push({ cmd: "window.startDragging" }); },
  };
  window.__TAURI__ = { core: { invoke, Channel }, window: { getCurrentWindow: () => win } };
  try {
    const key = "little-alexey.settings";
    const s = JSON.parse(localStorage.getItem(key) || "{}");
    s.music = false;
    // #…&theme=<id> chooses the theme as if it had been saved (the page applies it before paint).
    const theme = (location.hash.match(/(?:^#|&)theme=([\w-]+)/) || [])[1];
    if (theme) s.theme = theme;
    localStorage.setItem(key, JSON.stringify(s));
  } catch { /* storage is optional */ }
})();
