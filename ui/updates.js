"use strict";
// Updates of Little Alexey itself (0.9.0). At start: one quiet check; nothing is shown when there
// is no update or the check fails. «Проверить компоненты» also shows the app's own state in the same
// window. The installer is downloaded, its signature checked by the app, and only then started; it
// is never started while downloads run.
(() => {
  const dialog = document.querySelector("#app-update-dialog");
  if (!dialog) return;
  const $id = (id) => document.getElementById(id);
  const text = $id("app-update-text");
  const notes = $id("app-update-notes");
  const bar = $id("app-update-bar");
  const status = $id("app-update-status");
  const install = $id("app-update-install");
  const later = $id("app-update-later");
  const line = $id("app-update-line");
  let info = null;
  let installing = false;

  const busy = () => !!document.querySelector('#tasks .task[data-state="active"], #tasks .task[data-state="queued"]');
  const checking = () => !!window.LittleAlexeySelftest?.running;

  async function check() {
    info = await invoke("app_update_check");
    return info;
  }

  function offer() {
    text.textContent = `Доступна версия ${info.version} (у вас ${info.current}).`;
    notes.textContent = (info.notes || "").trim();
    notes.hidden = !notes.textContent;
    bar.hidden = true;
    status.textContent = "";
    install.disabled = false;
    if (!dialog.open) dialog.showModal();
  }

  async function quiet() {
    // The offer waits until «Проверить приложение» is over.
    if (checking()) { setTimeout(() => void quiet(), 60000); return; }
    try {
      if ((await check()).available) offer();
    } catch (error) {
      logEvent("INFO", "update", "update.check_failed", String(error));
    }
  }

  /** The line in the components window. */
  async function manual() {
    if (!line) return;
    line.hidden = false;
    line.dataset.state = "";
    line.replaceChildren("Little Alexey: проверка обновлений…");
    try {
      await check();
      if (!info.configured) {
        line.textContent = `Little Alexey ${info.current}: источник обновлений в этой сборке не настроен.`;
        line.dataset.state = "warning";
      } else if (info.available) {
        line.textContent = `Little Alexey: доступна версия ${info.version} (у вас ${info.current}). `;
        const open = document.createElement("button");
        open.type = "button";
        open.className = "link-button";
        open.textContent = "Подробнее";
        open.addEventListener("click", offer);
        line.append(open);
        line.dataset.state = "available";
      } else {
        line.textContent = `Little Alexey ${info.current}: установлена последняя версия.`;
        line.dataset.state = "ok";
      }
    } catch (error) {
      line.textContent = String(error);
      line.dataset.state = "warning";
    }
  }

  install.addEventListener("click", async () => {
    if (installing) return;
    if (busy()) {
      status.textContent = "Сейчас идут загрузки. Установите обновление после их окончания.";
      return;
    }
    if (checking()) {
      status.textContent = "Идёт проверка приложения. Установите обновление после её окончания.";
      return;
    }
    installing = true;
    install.disabled = true;
    later.disabled = true;
    bar.hidden = false;
    status.textContent = "Скачивание обновления…";
    const progress = new Channel();
    progress.onmessage = ({ downloaded, total }) => {
      const percent = total ? Math.min(100, Math.round((downloaded / total) * 100)) : 0;
      bar.style.setProperty("--p", String(percent));
      bar.querySelector(".bar-text").textContent = total ? percent + "%" : (downloaded / 1048576).toFixed(1) + " МБ";
    };
    try {
      await invoke("app_update_install", { progress });
      status.textContent = "Подпись проверена. Установка: приложение перезапустится.";
    } catch (error) {
      status.textContent = String(error);
      install.disabled = false;
      logEvent("WARN", "update", "update.install_failed", String(error));
    } finally {
      progress.onmessage = () => {};
      installing = false;
      later.disabled = false;
    }
  });
  dialog.addEventListener("cancel", (event) => { if (installing) event.preventDefault(); });

  $id("check-components")?.addEventListener("click", () => void manual());
  setTimeout(() => void quiet(), 6000);
  window.LittleAlexeyUpdates = { check, manual, quiet };
})();
