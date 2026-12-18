#!/usr/bin/env python3
"""Little Alexey UI tests (UI level of tests/run_tests.py).

Copies ui/ into a temporary folder, injects tests/ui/tauri_stub.js and scenarios.js (the application
files are not changed), opens every scenario in Chromium at 100/125/150/200 % DPI and at the minimum,
small (200 % on a 1920×1080 screen) and maximised window sizes, checks the layout and behaviour and
saves screenshots.

    python tests/ui/ui_test.py [--out DIR] [--quick]

Needs Python 3.10+, Pillow and Playwright with Chromium (pip install playwright pillow;
python -m playwright install chromium). Exit code 0 only when every check passed.
"""
from __future__ import annotations

import argparse
import functools
import http.server
import json
import shutil
import sys
import tempfile
import threading
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
UI = ROOT / "ui"
RED = "#ff6e6e"
SCENARIOS = ["main", "queue", "dropdown", "errors", "dialog", "playlist", "carousel", "journal", "advanced", "theme"]
DPI = [1.0, 1.25, 1.5, 2.0]
WINDOW = (1080, 730)          # default logical window size of 0.7.0 (client area incl. the title bar)
SIZES = {"min": (960, 650), "small200": (936, 492), "maximized": (1920, 1050)}

results: list[dict] = []


def record(case: str, status: str, details: str = "") -> None:
    results.append({"id": case, "status": status, "details": details})
    mark = {"PASS": "PASS", "FAIL": "FAIL"}.get(status, status)
    print(f"{mark:11} {case}{' — ' + details if details else ''}")


def prepare(tmp: Path) -> Path:
    site = tmp / "ui"
    shutil.copytree(UI, site)
    html = (site / "index.html").read_text(encoding="utf-8")
    html = html.replace('<script src="themes/themes.js"></script>', '<script src="__test/tauri_stub.js"></script>\n  <script src="themes/themes.js"></script>', 1)
    html = html.replace('<script src="app.js" defer></script>', '<script src="app.js" defer></script>\n  <script src="__test/scenarios.js" defer></script>', 1)
    (site / "index.html").write_text(html, encoding="utf-8")
    (site / "__test").mkdir()
    for name in ("tauri_stub.js", "scenarios.js"):
        shutil.copy(HERE / name, site / "__test" / name)
    shutil.copy(HERE / "states.html", site / "states.html")
    return site


def serve(site: Path) -> tuple[http.server.ThreadingHTTPServer, int]:
    class Quiet(http.server.SimpleHTTPRequestHandler):
        def log_message(self, *args) -> None:  # noqa: D401 - silence the access log
            pass
    handler = functools.partial(Quiet, directory=str(site))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, server.server_address[1]


def luminance(rgb) -> float:
    def channel(c: float) -> float:
        c /= 255
        return c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4
    r, g, b = rgb[:3]
    return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)


def contrast(a: float, b: float) -> float:
    hi, lo = max(a, b), min(a, b)
    return (hi + 0.05) / (lo + 0.05)


LAYOUT_JS = """() => {
  const r = (el) => el && el.getBoundingClientRect();
  const tb = r(document.querySelector('.titlebar'));
  const buttons = [...document.querySelectorAll('.titlebar-button')].map(r);
  const toast = document.querySelector('#toast');
  let overlap = null;
  if (toast && !toast.hidden) {
    const t = r(toast);
    const scope = document.querySelector('dialog[open]') || document;
    const sel = "button, input, select, textarea, a[href], summary, [role=button], [role=menuitem], [role=checkbox]";
    for (const el of scope.querySelectorAll(sel)) {
      if (toast.contains(el) || !el.getClientRects().length) continue;
      const b = r(el);
      if (b.width && b.height && !(t.right <= b.left || t.left >= b.right || t.bottom <= b.top || t.top >= b.bottom)) { overlap = (el.id || el.className || el.tagName) + ''; break; }
    }
  }
  return {
    overflowX: document.documentElement.scrollWidth - innerWidth,
    red: getComputedStyle(document.documentElement).getPropertyValue('--red').trim().toLowerCase(),
    theme: document.documentElement.dataset.theme,
    titlebar: tb && { h: tb.height, w: tb.width, top: tb.top },
    buttonsInside: buttons.length === 3 && buttons.every((b) => b.right <= innerWidth + 0.5 && b.width >= 40),
    toastVisible: !!(toast && !toast.hidden), toastOverlap: overlap,
  };
}"""


def magenta_pixels(path: Path) -> int:
    from PIL import Image
    im = Image.open(path).convert("RGB").reduce(2)
    return sum(1 for r, g, b in (im.get_flattened_data() if hasattr(im, 'get_flattened_data') else im.getdata()) if r > 170 and b > 170 and g < 80)


def run(out: Path, quick: bool) -> int:
    from playwright.sync_api import sync_playwright
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="la-ui-") as tmp:
        site = prepare(Path(tmp))
        server, port = serve(site)
        base = f"http://127.0.0.1:{port}"
        with sync_playwright() as pw:
            browser = pw.chromium.launch()

            def page_for(size, dpi):
                ctx = browser.new_context(viewport={"width": size[0], "height": size[1]}, device_scale_factor=dpi, locale="ru-RU")
                page = ctx.new_page()
                page.failed = []  # type: ignore[attr-defined]
                page.on("response", lambda resp: resp.status >= 400 and page.failed.append(f"{resp.status} {resp.url.replace(base, '')}"))
                page.on("pageerror", lambda exc: page.failed.append(f"JS {exc}"))
                return ctx, page

            def open_scenario(scenario, size=WINDOW, dpi=1.0, extra=""):
                ctx, page = page_for(size, dpi)
                page.goto(f"{base}/index.html#scenario={scenario}{extra}")
                page.wait_for_function("document.documentElement.dataset.scenarioReady === 'true'", timeout=10000)
                page.wait_for_timeout(700)
                return ctx, page

            dpis = [1.0, 1.5] if quick else DPI
            for dpi in dpis:
                for scenario in SCENARIOS:
                    case = f"UI-{scenario}-{int(dpi * 100)}"
                    ctx, page = open_scenario(scenario, dpi=dpi)
                    shot = out / f"{scenario}_{int(dpi * 100)}.png"
                    page.screenshot(path=str(shot))
                    info = page.evaluate(LAYOUT_JS)
                    problems = []
                    if info["overflowX"] > 1:
                        problems.append(f"горизонтальная прокрутка {info['overflowX']} px")
                    if info["red"] != RED:
                        problems.append(f"--red = {info['red']}")
                    if info["theme"] != "wow-v2":
                        problems.append(f"тема {info['theme']}")
                    if not info["titlebar"] or abs(info["titlebar"]["h"] - 31) > 1.5 or info["titlebar"]["top"] != 0:
                        problems.append(f"строка заголовка {info['titlebar']}")
                    if not info["buttonsInside"]:
                        problems.append("кнопки окна за краем")
                    if info["toastOverlap"]:
                        problems.append(f"уведомление перекрывает {info['toastOverlap']}")
                    if page.failed:  # type: ignore[attr-defined]
                        problems.append("ошибки загрузки: " + "; ".join(page.failed[:4]))  # type: ignore[attr-defined]
                    record(case, "FAIL" if problems else "PASS", "; ".join(problems))
                    ctx.close()

            for name, size in SIZES.items():
                for scenario in (["main", "queue", "playlist", "errors"] if not quick else ["main"]):
                    case = f"UI-size-{name}-{scenario}"
                    ctx, page = open_scenario(scenario, size=size, extra="&folder=long" if scenario == "main" else "")
                    if name == "maximized":
                        # A modal dialog makes the rest of the window inert (also the title bar), so the
                        # state is switched the way the button does it.
                        page.evaluate("tauriWindow.toggleMaximize().then(syncMaximized)")
                        page.wait_for_timeout(150)
                    page.screenshot(path=str(out / f"size_{name}_{scenario}.png"))
                    info = page.evaluate(LAYOUT_JS)
                    scroll = page.evaluate("() => { const m = document.querySelector('main'); return m ? m.scrollHeight - m.clientHeight : 0 }")
                    problems = []
                    if info["overflowX"] > 1:
                        problems.append(f"горизонтальная прокрутка {info['overflowX']} px")
                    if not info["buttonsInside"]:
                        problems.append("кнопки окна за краем")
                    if info["toastOverlap"]:
                        problems.append(f"уведомление перекрывает {info['toastOverlap']}")
                    if name == "maximized" and page.evaluate("document.documentElement.dataset.maximized") != "true":
                        problems.append("значок «Восстановить» не включился")
                    record(case, "FAIL" if problems else "PASS", "; ".join(problems) + (f" (вертикальная прокрутка {scroll} px)" if scroll > 0 else ""))
                    ctx.close()

            # 0.7.0 grid: the drawn edges of the title plate, the hint line, both panels and the footnote
            # lie on the same two vertical lines (see --edge in style.css); the panel background reaches the
            # drawn frame on the right (no empty strip); the theme menu fits in the window.
            GRID_JS = """() => {
              const r = (s) => document.querySelector(s).getBoundingClientRect();
              const th = r('.talking-head'), intro = r('.intro'), dl = r('.download-card'), q = r('.queue'), fn = r('.footnote');
              const bg = getComputedStyle(document.querySelector('.queue'), '::before');
              const fr = getComputedStyle(document.querySelector('.queue'), '::after');
              const p = r('.portrait');
              return { left: [th.left + 3, intro.left, dl.left, fn.left], right: [th.right - 3, intro.right + 4, q.right, fn.right],
                       bgRight: bg.right, frameRight: fr.right, frameLeft: fr.left,
                       portrait: { top: p.top - th.top, bottom: th.bottom - p.bottom, left: p.left - th.left } };
            }"""
            for name, size, dpi in (("100", WINDOW, 1.0), ("125", WINDOW, 1.25), ("150", WINDOW, 1.5), ("200", WINDOW, 2.0),
                                    ("min", SIZES["min"], 1.0), ("small", SIZES["small200"], 1.0),
                                    ("maximized", SIZES["maximized"], 1.0)):
                ctx, page = open_scenario("main", size=size, dpi=dpi)
                g = page.evaluate(GRID_JS)
                problems = []
                if max(g["left"]) - min(g["left"]) > 1.01:
                    problems.append(f"левые края {[round(v, 1) for v in g['left']]}")
                if max(g["right"]) - min(g["right"]) > 1.01:
                    problems.append(f"правые края {[round(v, 1) for v in g['right']]}")
                if g["bgRight"] != "2px" or g["frameRight"] != "-1.5px" or g["frameLeft"] != "-12px":
                    problems.append(f"фон/рамка панели {g['bgRight']} {g['frameLeft']} {g['frameRight']}")
                pt = g["portrait"]
                if abs(pt["top"] - pt["bottom"]) > 1.01 or abs(pt["left"] - pt["top"]) > 1.01:
                    problems.append(f"портрет в плашке {pt}")
                record(f"UI-grid-{name}", "FAIL" if problems else "PASS",
                       "; ".join(problems) or f"края {round(g['left'][0], 1)}…{round(g['right'][0], 1)}, портрет {pt}")
                ctx.close()

            for name, size in (("normal", WINDOW), ("small", SIZES["small200"])):
                ctx, page = open_scenario("theme", size=size)
                m = page.evaluate("""() => {
                  const menu = document.querySelector('#theme-menu'), b = menu.getBoundingClientRect();
                  const cards = [...menu.querySelectorAll('.theme-card')], slots = [...menu.querySelectorAll('.theme-slot')];
                  const cols = new Set(slots.map((s) => Math.round(s.getBoundingClientRect().left))).size;
                  return { inside: b.left >= 0 && b.top >= 0 && b.right <= innerWidth + .5 && b.bottom <= innerHeight + .5,
                           cards: cards.map((c) => [c.querySelector('strong').textContent, c.getAttribute('aria-checked')]),
                           slots: slots.map((s) => [s.querySelector('strong').textContent, s.disabled, s.querySelector('small').textContent]),
                           cols, theme: document.documentElement.dataset.theme,
                           motion: !!menu.querySelector('[role=menuitemcheckbox]') };
                }""")
                problems = []
                if m["cards"] != [["Classic", "true"], ["Survival", "false"]]:
                    problems.append(f"темы {m['cards']}")
                if [s[0] for s in m["slots"]] != ["Тема 03", "Тема 04", "Тема 05"] or not all(s[1] and s[2] == "В разработке" for s in m["slots"]):
                    problems.append(f"будущие темы {m['slots']}")
                if m["cols"] != 2:
                    problems.append(f"столбцов {m['cols']}")
                if m["theme"] != "wow-v2":
                    problems.append(f"id темы {m['theme']}")
                if not m["motion"]:
                    problems.append("нет настройки анимаций")
                if not m["inside"]:
                    problems.append("меню выходит за окно")
                page.screenshot(path=str(out / f"theme_menu_{name}.png"))
                record(f"UI-theme-menu-{name}", "FAIL" if problems else "PASS", "; ".join(problems) or "Classic (wow-v2) выбрана, Survival доступна, 3 места «В разработке» 2×2")
                ctx.close()

            # ---------- 0.7.x Survival: its own stylesheet, nothing of Classic, all screens ----------
            SURVIVAL_JS = """() => {
              const sheets = [...document.querySelectorAll('link[data-skin]')].map((l) => [l.dataset.skin, l.media]);
              const classic = [];
              const props = ['backgroundImage', 'borderImageSource', 'maskImage', 'webkitMaskImage', 'listStyleImage', 'content'];
              for (const el of document.querySelectorAll('*')) {
                // The Classic card of the theme menu shows Classic on purpose (its own preview).
                if (!el.getClientRects().length || el.closest('[data-preview="wow-v2"]')) continue;
                for (const pseudo of [null, '::before', '::after']) {
                  const cs = getComputedStyle(el, pseudo);
                  for (const prop of props) {
                    const v = cs[prop] || '';
                    if (/assets\\/(ui|icons)\\//.test(v)) classic.push((el.id || el.className || el.tagName) + (pseudo || '') + ' ' + prop);
                  }
                }
                if ((el.tagName === 'IMG' || el.tagName === 'VIDEO') && /assets\\/ui\\//.test(el.currentSrc || el.src || '')) classic.push('img ' + (el.className || el.id));
              }
              const gold = [...document.querySelectorAll('h2, label, .brand-name, .wow-button, .task-title, .menu h3')]
                .filter((e) => e.getClientRects().length && getComputedStyle(e).color === 'rgb(255, 209, 0)').map((e) => e.className || e.tagName);
              return { sheets, classic: [...new Set(classic)].slice(0, 6), gold: gold.slice(0, 4) };
            }"""
            sv_scenarios = SCENARIOS + ["controls", "live"]
            for dpi in ([1.0, 2.0] if quick else DPI):
                for scenario in sv_scenarios:
                    case = f"UI-survival-{scenario}-{int(dpi * 100)}"
                    ctx, page = open_scenario(scenario, dpi=dpi, extra="&theme=survival")
                    page.screenshot(path=str(out / f"survival_{scenario}_{int(dpi * 100)}.png"))
                    info = page.evaluate(LAYOUT_JS)
                    sv = page.evaluate(SURVIVAL_JS)
                    problems = []
                    if info["theme"] != "survival":
                        problems.append(f"тема {info['theme']}")
                    if sv["sheets"] != [["wow-v2", "not all"], ["survival", "all"]]:
                        problems.append(f"стили {sv['sheets']}")
                    if sv["classic"]:
                        problems.append("ресурсы Classic: " + ", ".join(sv["classic"]))
                    if sv["gold"]:
                        problems.append("золотой текст: " + ", ".join(sv["gold"]))
                    if info["overflowX"] > 1:
                        problems.append(f"горизонтальная прокрутка {info['overflowX']} px")
                    if not info["titlebar"] or abs(info["titlebar"]["h"] - 27) > 1.5 or info["titlebar"]["top"] != 0:
                        problems.append(f"строка заголовка {info['titlebar']}")
                    if not info["buttonsInside"]:
                        problems.append("кнопки окна за краем")
                    if info["toastOverlap"]:
                        problems.append(f"уведомление перекрывает {info['toastOverlap']}")
                    if page.failed:  # type: ignore[attr-defined]
                        problems.append("ошибки загрузки: " + "; ".join(page.failed[:4]))  # type: ignore[attr-defined]
                    record(case, "FAIL" if problems else "PASS", "; ".join(problems))
                    ctx.close()

            for name, size in SIZES.items():
                for scenario in (["main", "queue", "playlist"] if not quick else ["main"]):
                    ctx, page = open_scenario(scenario, size=size, extra="&theme=survival" + ("&folder=long" if scenario == "main" else ""))
                    if name == "maximized":
                        page.evaluate("tauriWindow.toggleMaximize().then(syncMaximized)")
                        page.wait_for_timeout(150)
                    page.screenshot(path=str(out / f"survival_size_{name}_{scenario}.png"))
                    info = page.evaluate(LAYOUT_JS)
                    clipped = page.evaluate("""() => [...document.querySelectorAll('.wow-button, .dialog-button, .item-name, h2, label, .brand-name')]
                      .filter((e) => e.getClientRects().length && e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).textOverflow !== 'ellipsis').map((e) => e.id || e.textContent.trim().slice(0, 20))""")
                    problems = []
                    if info["overflowX"] > 1:
                        problems.append(f"горизонтальная прокрутка {info['overflowX']} px")
                    if not info["buttonsInside"]:
                        problems.append("кнопки окна за краем")
                    if clipped:
                        problems.append("обрезан текст: " + ", ".join(clipped[:4]))
                    record(f"UI-survival-size-{name}-{scenario}", "FAIL" if problems else "PASS", "; ".join(problems))
                    ctx.close()

            # Contrast of Survival text from computed colours over the composited backgrounds.
            CONTRAST_JS = """(sel) => {
              const el = document.querySelector(sel); if (!el || !el.getClientRects().length) return null;
              const parse = (c) => { const m = c.match(/[\\d.]+/g).map(Number); return { r: m[0], g: m[1], b: m[2], a: m.length > 3 ? m[3] : 1 }; };
              const layers = []; for (let e = el; e; e = e.parentElement) { const bg = parse(getComputedStyle(e).backgroundColor); if (bg.a > 0) layers.push(bg); }
              let base = { r: 8, g: 8, b: 8 };
              for (const l of layers.reverse()) base = { r: l.r * l.a + base.r * (1 - l.a), g: l.g * l.a + base.g * (1 - l.a), b: l.b * l.a + base.b * (1 - l.a) };
              const fg = parse(getComputedStyle(el).color);
              return { fg: [fg.r, fg.g, fg.b], bg: [base.r, base.g, base.b] };
            }"""
            pages = {}
            for scenario, selector in (("queue", ".hint"), ("queue", ".platforms-label"), ("queue", ".brand-subtitle"), ("queue", "label"), ("queue", ".task-line"),
                                       ("queue", ".task[data-state='active'] .task-status"), ("queue", ".task[data-state='error'] .task-status"),
                                       ("queue", ".task[data-state='done'] .task-status"), ("queue", ".task[data-state='cancelled'] .task-status"),
                                       ("main", ".empty small"), ("queue", ".footnote"), ("queue", "#format-note"), ("queue", ".count"),
                                       ("queue", ".bar:not([hidden]) .bar-text")):
                if scenario not in pages:
                    pages[scenario] = open_scenario(scenario, extra="&theme=survival")
                page = pages[scenario][1]
                c = page.evaluate(CONTRAST_JS, selector)
                if not c:
                    record(f"UI-survival-contrast-{selector}", "NOT TESTED", "элемент не показан")
                    continue
                ratio = contrast(luminance(c["fg"]), luminance(c["bg"]))
                record(f"UI-survival-contrast-{selector}", "PASS" if ratio >= 4.5 else "FAIL", f"{ratio:.1f}:1")
            for ctx, _ in pages.values():
                ctx.close()

            # Switching: the choice is saved and applied before the first paint after a restart.
            ctx, page = open_scenario("main")
            page.click("#theme-button")
            page.click(".theme-card:has-text('Survival')")
            page.wait_for_timeout(150)
            after_click = page.evaluate("[document.documentElement.dataset.theme, JSON.parse(localStorage.getItem('little-alexey.settings')).theme]")
            page.evaluate("location.hash = '#scenario=main'")
            page.reload(wait_until="commit")
            page.wait_for_selector("body", state="attached")
            early = page.evaluate("document.documentElement.dataset.theme")   # before app.js has run
            page.wait_for_function("document.documentElement.dataset.scenarioReady === 'true'", timeout=10000)
            sheets = page.evaluate("[...document.querySelectorAll('link[data-skin]')].map((l) => l.media)")
            page.click("#theme-button")
            page.click(".theme-card:has-text('Classic')")
            back = page.evaluate("[document.documentElement.dataset.theme, [...document.querySelectorAll('link[data-skin]')].map((l) => l.media)]")
            ok = after_click == ["survival", "survival"] and early == "survival" and sheets == ["not all", "all"] and back == ["wow-v2", ["all", "not all"]]
            record("UI-theme-switch-persist", "PASS" if ok else "FAIL", f"после выбора {after_click}, после перезапуска {early} {sheets}, обратно {back}")
            ctx.close()

            # Effects: power-on and the active-row stripe run only with «Анимации интерфейса» on and
            # without the system's reduced-motion setting.
            for label, extra, reduce, expect in (("on", "&motion=on", False, True), ("off", "", False, False), ("reduced", "&motion=on", True, False)):
                ctx = browser.new_context(viewport={"width": WINDOW[0], "height": WINDOW[1]}, locale="ru-RU", reduced_motion="reduce" if reduce else "no-preference")
                page = ctx.new_page()
                page.goto(f"{base}/index.html#scenario=queue{extra}")
                page.wait_for_function("document.documentElement.dataset.scenarioReady === 'true'", timeout=10000)
                page.evaluate("applyTheme('survival')")
                power = page.evaluate("[document.documentElement.dataset.power || '', getComputedStyle(document.querySelector('.panel')).animationName]")
                stripe = page.evaluate("getComputedStyle(document.querySelector(\".task[data-state='active']\"), '::before').animationName")
                done_stripe = page.evaluate("getComputedStyle(document.querySelector(\".task[data-state='done']\"), '::before').animationName")
                page.wait_for_timeout(800)
                power_after = page.evaluate("document.documentElement.dataset.power || ''")
                running = power[1] == "sv-power-on" and stripe == "sv-breathe"
                ok = power[0] == "on" and power_after == "" and done_stripe == "none" and (running if expect else (power[1] == "none" and stripe == "none"))
                record(f"UI-survival-effects-{label}", "PASS" if ok else "FAIL", f"power={power} после={power_after!r} активная={stripe} готовая={done_stripe}")
                ctx.close()

            # Cancelling through the real queue (both themes): active, waiting, retry, late cancel.
            for theme in ("wow-v2", "survival"):
                ctx, page = open_scenario("live", extra=f"&theme={theme}")
                page.wait_for_function("document.querySelector('#tasks .task[data-state=active]')", timeout=5000)
                tasks = page.evaluate("[...document.querySelectorAll('#tasks .task')].map((t) => t.dataset.task)")  # newest first
                first, second, third = tasks[2], tasks[1], tasks[0]
                btn = page.locator(f".task[data-task='{first}'] .task-action")
                geometry = btn.bounding_box()
                aria = btn.get_attribute("aria-label")
                tip = btn.get_attribute("data-tip")
                btn.focus()
                page.keyboard.press("Enter")          # keyboard works
                page.wait_for_function(f"document.querySelector(\".task[data-task='{first}']\").dataset.state === 'cancelled'", timeout=5000)
                page.locator(f".task[data-task='{third}'] .task-action").click()   # still waiting
                page.wait_for_function(f"document.querySelector(\".task[data-task='{second}']\").dataset.state === 'active'", timeout=5000)
                page.locator(f".task[data-task='{first}'] .task-action").click(force=True)   # second click on a cancelled card = retry
                page.evaluate("window.__laSlow = false")
                page.wait_for_function(f"['done','warning'].includes(document.querySelector(\".task[data-task='{first}']\").dataset.state)", timeout=20000)
                page.wait_for_function(f"['done','warning'].includes(document.querySelector(\".task[data-task='{second}']\").dataset.state)", timeout=20000)
                late = page.evaluate(f"__TAURI__.core.invoke('cancel_download', {{ task: {second} }})")
                state = page.evaluate("Object.fromEntries([...document.querySelectorAll('#tasks .task')].map((t) => [t.dataset.task, [t.dataset.state, t.querySelector('.task-status').textContent, t.querySelector('.task-action').hidden]]))")
                calls = page.evaluate("window.__laCalls")
                started = [str(c["args"].get("task")) for c in calls if c["cmd"] == "download_video"]
                problems = []
                if not geometry or geometry["width"] < 22 or geometry["height"] < 22:
                    problems.append(f"область нажатия {geometry}")
                if not aria or not aria.startswith("Отменить загрузку") or tip != "Отменить загрузку":
                    problems.append(f"подпись {aria!r} {tip!r}")
                if state[third][:2] != ["cancelled", "Отменено"] or third in started:
                    problems.append(f"ожидающая {state[third]}, запускалась={third in started}")
                if started.count(first) != 2:
                    problems.append(f"повтор не запустился: {started}")
                if late != "notRunning" or state[second][0] not in ("done", "warning"):
                    problems.append(f"поздняя отмена {late} {state[second]}")
                if not state[second][2]:
                    problems.append("кнопка осталась у готовой задачи")
                record(f"UI-cancel-queue-{theme}", "FAIL" if problems else "PASS", "; ".join(problems) or f"активная и ожидающая отменены, повтор выполнен, поздняя отмена → {late}")
                ctx.close()

            # ---------- 0.8.0/0.8.1 sound sets (real playback in Chromium; no speakers needed) ----------
            abrowser = pw.chromium.launch(args=["--autoplay-policy=no-user-gesture-required"])
            def audio_page(theme):
                actx = abrowser.new_context(viewport={"width": WINDOW[0], "height": WINDOW[1]}, locale="ru-RU")
                apage = actx.new_page()
                apage.failed = []  # type: ignore[attr-defined]
                apage.on("pageerror", lambda exc: apage.failed.append(str(exc)))
                apage.goto(f"{base}/index.html#scenario=main&theme={theme}")
                apage.wait_for_function("document.documentElement.dataset.scenarioReady === 'true'", timeout=10000)
                apage.evaluate("window.__ev = []; LittleAlexeyAudio.onEvent((e, d) => __ev.push([e, d]))")
                return actx, apage
            events = lambda page, kind: [e[1] for e in page.evaluate("__ev") if e[0] == kind]

            actx, page = audio_page("survival")
            count = page.evaluate("LittleAlexeyAudio.state().voice.count")
            for _ in range(count + 1):
                page.click("#avatar")
                page.wait_for_timeout(120)
            page.wait_for_timeout(600)
            voices = events(page, "voice")
            ok = voices == list(range(1, count + 1)) + [1] and 1 <= count <= 10
            record("UI-audio-survival-voice-order", "PASS" if ok else "FAIL", f"реплики {voices}, в наборе {count}, ошибки {events(page, 'error')}")
            page.wait_for_timeout(1500)
            mem = page.evaluate("LittleAlexeyAudio.state().memory")
            ok = mem["decodedBytes"] == 0 and mem["compressedBytes"] < 512 * 1024
            record("UI-audio-voice-no-buffers-kept", "PASS" if ok else "FAIL", f"после {count + 1} реплик: декодировано {mem['decodedBytes']} Б, сжатых {mem['compressedBytes'] // 1024} КБ")
            page.evaluate("LittleAlexeyAudio.questComplete(501); LittleAlexeyAudio.questComplete(501); LittleAlexeyAudio.questComplete(502)")
            page.wait_for_timeout(400)
            ok = events(page, "sfx") == [501] and events(page, "sfx-skipped") == [502]
            record("UI-audio-survival-complete-once", "PASS" if ok else "FAIL", f"звук {events(page, 'sfx')}, пропущено при звучащем {events(page, 'sfx-skipped')}")
            page.evaluate("LittleAlexeyAudio.setMusic(true)")
            page.wait_for_function("LittleAlexeyAudio.state().music.playing", timeout=15000)
            page.wait_for_timeout(1500)
            mem = page.evaluate("LittleAlexeyAudio.state().memory")
            # 0.8.1: the theme is streamed — no decoded music; one Blob of the compressed file.
            ok = mem["blobs"] == 1 and mem["blobBytes"] < 8 * 2**20 and mem["decodedBytes"] < 8 * 2**20
            record("UI-audio-music-streamed", "PASS" if ok else "FAIL", f"Blob {mem['blobs']} ({mem['blobBytes'] / 2**20:.1f} МБ), декодировано {mem['decodedBytes'] / 2**20:.1f} МБ, плееров {mem['decks']}")
            page.evaluate("LittleAlexeyAudio.seekMusic(232)")
            decks = []
            for _ in range(40):
                page.wait_for_timeout(250)
                decks.append(page.evaluate("[LittleAlexeyAudio.state().music.decks, LittleAlexeyAudio.state().music.time]"))
            wrapped = any(d[1] < 10 for d in decks[-8:]) and max(d[0] for d in decks) == 2 and decks[-1][0] == 1
            record("UI-audio-survival-music-loop", "PASS" if wrapped else "FAIL", f"переход в начало: {decks[-1]}, наибольшее число дорожек {max(d[0] for d in decks)}")
            mem = page.evaluate("LittleAlexeyAudio.state().memory")
            record("UI-audio-loop-no-accumulation", "PASS" if mem["decks"] == 1 and mem["blobs"] == 1 else "FAIL", f"после перехода: плееров {mem['decks']}, Blob {mem['blobs']}")
            page.evaluate("applyTheme('wow-v2')")
            samples = []
            for _ in range(14):
                samples.append(page.evaluate("[LittleAlexeyAudio.state().theme, LittleAlexeyAudio.state().music.decks]"))
                page.wait_for_timeout(100)
            page.wait_for_timeout(1500)
            after = page.evaluate("LittleAlexeyAudio.state()")
            ok = all(d <= 1 for _, d in samples) and after["theme"] == "wow-v2" and after["music"]["playing"] and after["music"]["decks"] == 1
            record("UI-audio-theme-switch-music", "PASS" if ok else "FAIL", f"во время смены {samples[::3]}, после {after['theme']} {after['music']['decks']}")
            for i in range(6):
                page.evaluate(f"applyTheme('{'survival' if i % 2 == 0 else 'wow-v2'}')")
                page.wait_for_timeout(1200)
            page.wait_for_timeout(1500)
            st = page.evaluate("LittleAlexeyAudio.state()")
            ok = st["theme"] == "wow-v2" and st["music"]["playing"] and st["memory"]["decks"] <= 2 and st["memory"]["players"] <= 3 and st["memory"]["blobs"] <= 3
            record("UI-audio-theme-switch-releases", "PASS" if ok else "FAIL", f"после 6 смен: дорожек {st['memory']['decks']}, плееров {st['memory']['players']} (всего за сеанс), Blob {st['memory']['blobs']} ({st['memory']['blobBytes'] / 2**20:.1f} МБ)")
            page.evaluate("LittleAlexeyAudio.setMusic(false)")
            page.wait_for_timeout(900)
            st = page.evaluate("LittleAlexeyAudio.state()")
            ok = st["memory"]["decks"] == 0 and not st["music"]["playing"]
            page.wait_for_timeout(31000)   # a stopped track stays loaded 30 s (quick «Музыка» on continues it)
            st2 = page.evaluate("LittleAlexeyAudio.state()")
            ok = ok and st2["memory"]["loaded"] == 0 and st2["memory"]["blobs"] == 0
            record("UI-audio-music-off-releases", "PASS" if ok else "FAIL", f"сразу: дорожек {st['memory']['decks']}; через 31 с: загружено {st2['memory']['loaded']}, Blob {st2['memory']['blobs']}")
            page.evaluate("applyTheme('survival')")
            page.wait_for_timeout(1500)
            st = page.evaluate("LittleAlexeyAudio.state()")
            ok = st["theme"] == "survival" and not st["music"]["playing"] and not st["music"]["wanted"] and st["memory"]["blobs"] == 0
            record("UI-audio-music-off-theme-switch", "PASS" if ok else "FAIL", f"тема {st['theme']}, музыка {st['music']}")
            page.evaluate("LittleAlexeyAudio.setMusic(true)")
            page.wait_for_function("LittleAlexeyAudio.state().music.playing", timeout=15000)
            page.wait_for_timeout(1200)
            pos = page.evaluate("LittleAlexeyAudio.state().music")
            ok = pos["playing"] and pos["decks"] == 1 and pos["time"] > 2.5
            record("UI-audio-music-resume", "PASS" if ok else "FAIL", f"после выключения и смены темы: играет {pos['playing']}, позиция {pos['time']:.1f} с")
            record("UI-audio-no-errors", "FAIL" if page.failed or events(page, "error") else "PASS", "; ".join(page.failed + [str(e) for e in events(page, 'error')]))  # type: ignore[attr-defined]
            actx.close()

            actx, page = audio_page("wow-v2")
            for _ in range(7):
                page.click("#avatar")
                page.wait_for_timeout(150)
            voices = events(page, "voice")
            ok = voices == [1, 2, 3, 4, 5, 6, 1]
            record("UI-audio-classic-voices-unchanged", "PASS" if ok else "FAIL", f"реплики {voices}")
            actx.close()

            # A cancelled task gets no completion sound; a finished one gets exactly one.
            actx, page = audio_page("survival")
            page.evaluate("window.__laSlow = true; for (const t of ['A', 'B']) enqueue(createTask(t, 'youtube', {url: 'https://example.invalid', directory: 'C:\\\\Demo', output: {kind: 'video', container: 'mp4'}, captions: null}))")
            page.wait_for_function("document.querySelector('#tasks .task[data-state=active]')", timeout=5000)
            first = page.evaluate("document.querySelector('#tasks .task[data-state=active]').dataset.task")
            page.click(f".task[data-task='{first}'] .task-action")
            page.wait_for_function(f"document.querySelector(\".task[data-task='{first}']\").dataset.state === 'cancelled'", timeout=5000)
            page.evaluate("window.__laSlow = false")
            page.wait_for_function("[...document.querySelectorAll('#tasks .task')].some((t) => t.dataset.state === 'done')", timeout=15000)
            page.wait_for_timeout(300)
            played = events(page, "sfx")
            done = page.evaluate("[...document.querySelectorAll('#tasks .task')].filter((t) => t.dataset.state === 'done').map((t) => +t.dataset.task)")
            ok = played == done and int(first) not in played
            record("UI-audio-no-sound-on-cancel", "PASS" if ok else "FAIL", f"звук для {played}, готово {done}, отменена {first}")
            actx.close()
            abrowser.close()

            # ---------- 0.9.0: several links pasted at once ----------
            paste_js = "(t) => { const dt = new DataTransfer(); dt.setData('text/plain', t); const e = new ClipboardEvent('paste', {clipboardData: dt, bubbles: true, cancelable: true}); videoUrl.dispatchEvent(e); return e.defaultPrevented; }"
            batch_state = "() => ({ count: document.querySelector('#batch-count').textContent, rows: [...document.querySelectorAll('.batch-row')].map((r) => [r.querySelector('.batch-url').title, r.dataset.supported]), hidden: document.querySelector('#batch').hidden, label: document.querySelector('#download-label').textContent, input: videoUrl.value })"
            for theme in ("wow-v2", "survival"):
                ctx, page = open_scenario("main", extra=f"&theme={theme}")
                text = ("Смотри: https://youtu.be/aaaaaaaaaa1, и ещё https://youtu.be/aaaaaaaaaa1\n"
                        "https://www.instagram.com/p/Dg7o2IxFV72/?img_index=2 https://www.instagram.com/p/Dg7o2IxFV72/?img_index=3\n"
                        "(https://example.com/video) https://vkvideo.ru/video-1_2.")
                page.evaluate("videoUrl.value = ''")   # the scenario fills the field with a link
                prevented = page.evaluate(paste_js, text)
                st = page.evaluate(batch_state)
                urls = [r[0] for r in st["rows"]]
                ok = (prevented and not st["hidden"] and len(urls) == 5 and urls.count("https://youtu.be/aaaaaaaaaa1") == 1
                      and "https://www.instagram.com/p/Dg7o2IxFV72/?img_index=2" in urls and "https://www.instagram.com/p/Dg7o2IxFV72/?img_index=3" in urls
                      and "https://vkvideo.ru/video-1_2" in urls and ["https://example.com/video", "false"] in st["rows"]
                      and st["label"] == "Скачать все (4)" and "не поддерживается: 1" in st["count"])
                record(f"UI-batch-parse-{theme}", "PASS" if ok else "FAIL", f"{st['count']}; {st['label']}; {urls}")
                page.screenshot(path=str(out / f"batch_{theme}.png"))
                # Remove links one by one: with one left the ordinary form is back.
                page.click(".batch-row[data-supported='false'] .batch-remove")
                while page.evaluate("document.querySelectorAll('.batch-row').length") > 1:
                    page.click(".batch-row .batch-remove")
                st = page.evaluate(batch_state)
                ok = st["hidden"] and st["input"].startswith("https://") and st["label"] in ("Скачать видео", "Скачать аудио")
                record(f"UI-batch-remove-{theme}", "PASS" if ok else "FAIL", f"поле: {st['input']}; кнопка: {st['label']}; список скрыт: {st['hidden']}")
                ctx.close()

            # Download all: each supported link is its own task; a carousel opens its dialog in turn.
            ctx, page = open_scenario("main")
            page.evaluate("window.__laFolder = 'C:\\\\Тест папка'; setFolder('C:\\\\Тест папка')")
            before = page.evaluate("document.querySelectorAll('#tasks .task').length")
            page.evaluate("videoUrl.value = ''")
            page.evaluate(paste_js, "https://youtu.be/aaaaaaaaaa1 https://youtu.be/aaaaaaaaaa2 https://www.instagram.com/p/Dg7o2IxFV72/ https://example.com/x https://youtu.be/aaaaaaaaaa3")
            page.click("#download")
            page.wait_for_selector("#playlist-dialog[open]", timeout=5000)
            after_two = page.evaluate("document.querySelectorAll('#tasks .task').length") - before
            page.click("#playlist-download")
            page.wait_for_function(f"document.querySelectorAll('#tasks .task').length >= {before} + 5", timeout=8000)
            page.wait_for_timeout(300)
            st = page.evaluate(batch_state)
            added = page.evaluate("document.querySelectorAll('#tasks .task').length") - before
            ok = after_two == 2 and added == 5 and [r[1] for r in st["rows"]] == ["false"] and st["label"] == "Скачать все (0)"
            record("UI-batch-download-all", "PASS" if ok else "FAIL", f"до диалога карусели задач: {after_two}; всего добавлено: {added} (2 + 2 из карусели + 1); осталась неподдерживаемая: {st['rows']}")
            page.evaluate(paste_js, " ".join(f"https://youtu.be/bbbbbbbbb{i:02d}" for i in range(40)))
            st = page.evaluate(batch_state)
            page.evaluate("document.querySelector('#batch-clear').click(); videoUrl.value = 'https://youtu.be/ccccccccc01'")
            page.evaluate(paste_js, "https://youtu.be/ccccccccc02")
            st2 = page.evaluate(batch_state)
            record("UI-batch-joins-typed-link", "PASS" if [r[0] for r in st2["rows"]] == ["https://youtu.be/ccccccccc01", "https://youtu.be/ccccccccc02"] and st2["input"] == "" else "FAIL", str(st2["rows"]))
            record("UI-batch-long-list", "PASS" if st["label"] == "Скачать все (40)" and len(st["rows"]) == 41 else "FAIL", f"{st['count']}; {st['label']}")
            ctx.close()

            # ---------- 0.9.0: event targets that are not elements (document, text) ----------
            ctx, page = open_scenario("main")
            page.evaluate("""() => {
                document.dispatchEvent(new FocusEvent('focusin', { bubbles: true }));
                document.dispatchEvent(new PointerEvent('pointerover', { bubbles: true }));
                document.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
                const text = document.querySelector('.footnote-text').lastChild;
                text.dispatchEvent(new PointerEvent('pointerover', { bubbles: true }));
                text.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
            }""")
            page.wait_for_timeout(200)
            errors = [e for e in page.failed if e.startswith("JS")]  # type: ignore[attr-defined]
            record("UI-event-target-not-element", "FAIL" if errors else "PASS", "; ".join(errors) or "нет ошибок closest()")
            ctx.close()

            # ---------- 0.9.0: обновление самого приложения ----------
            for theme in ("wow-v2", "survival"):
                ctx, page = open_scenario("main", extra=f"&theme={theme}")
                page.evaluate("""window.__laUpdate = { configured: true, available: true, current: '0.9.0', version: '0.9.1',
                    notes: 'Исправлена загрузка Pinterest.\\nУлучшена проверка приложения.', date: '2027-01-10' }""")
                page.evaluate("LittleAlexeyUpdates.quiet()")
                page.wait_for_function("document.querySelector('#app-update-dialog').open", timeout=5000)
                page.wait_for_timeout(300)
                page.screenshot(path=str(out / f"app_update_{theme}.png"))
                offer = page.evaluate("[document.querySelector('#app-update-text').textContent, document.querySelector('#app-update-notes').textContent]")
                page.click("#app-update-install")
                page.wait_for_function("window.__laUpdateInstalled === true", timeout=5000)
                page.wait_for_timeout(200)
                status = page.evaluate("document.querySelector('#app-update-status').textContent")
                ok = "0.9.1" in offer[0] and "0.9.0" in offer[0] and "Pinterest" in offer[1] and "Подпись проверена" in status
                record(f"UI-app-update-offer-{theme}", "PASS" if ok else "FAIL", f"{offer[0]} / {status}")
                ctx.close()
            ctx, page = open_scenario("main")
            page.evaluate("window.__laUpdate = null; LittleAlexeyUpdates.quiet()")
            page.wait_for_timeout(600)
            silent = not page.evaluate("document.querySelector('#app-update-dialog').open")
            page.evaluate("window.__laUpdateError = 'Не удалось проверить обновление: сеть недоступна'; LittleAlexeyUpdates.quiet()")
            page.wait_for_timeout(600)
            silent_error = not page.evaluate("document.querySelector('#app-update-dialog').open")
            lines = []
            for state in ("null", "{configured:true,available:false,current:'0.9.0'}", "{configured:true,available:true,current:'0.9.0',version:'0.9.1'}"):
                page.evaluate(f"window.__laUpdateError = null; window.__laUpdate = {state}")
                page.evaluate("LittleAlexeyUpdates.manual()")
                page.wait_for_timeout(400)
                lines.append(page.evaluate("document.querySelector('#app-update-line').textContent"))
            ok = silent and silent_error and "не настроен" in lines[0] and "последняя версия" in lines[1] and "0.9.1" in lines[2]
            record("UI-app-update-quiet-and-manual", "PASS" if ok else "FAIL", f"тихо без обновления: {silent}; тихо при ошибке: {silent_error}; " + " | ".join(lines))
            # «Проверить приложение» running: the offer waits.
            page.evaluate("window.__laSlow = true; window.__laUpdate = {configured:true,available:true,current:'0.9.0',version:'0.9.1',notes:''}")
            page.click("#open-selftest")
            page.wait_for_function("window.LittleAlexeySelftest && window.LittleAlexeySelftest.running", timeout=5000)
            page.evaluate("document.querySelector('#app-update-dialog').open && document.querySelector('#app-update-dialog').close(); LittleAlexeyUpdates.quiet()")
            page.wait_for_timeout(600)
            deferred = not page.evaluate("document.querySelector('#app-update-dialog').open")
            page.click("#selftest-stop")
            page.wait_for_function("!document.querySelector('#selftest-again').hidden", timeout=120000)
            page.evaluate("document.querySelector('#selftest-dialog').close()")
            record("UI-app-update-waits-for-selftest", "PASS" if deferred else "FAIL", "предложение обновления отложено, пока идёт проверка" if deferred else "окно обновления открылось во время проверки")
            # Busy queue: installing is refused while downloads run.
            page.evaluate("window.__laSlow = true; window.__laUpdate = {configured:true,available:true,current:'0.9.0',version:'0.9.1',notes:''}")
            page.fill("#video-url", "https://www.youtube.com/watch?v=jNQXAC9IVRw")
            page.click("#download")
            page.wait_for_function("document.querySelector('#tasks .task[data-state=\"active\"]')", timeout=5000)
            page.evaluate("window.__laUpdateInstalled = false; LittleAlexeyUpdates.quiet()")
            page.wait_for_function("document.querySelector('#app-update-dialog').open", timeout=5000)
            page.click("#app-update-install")
            page.wait_for_timeout(300)
            refused = page.evaluate("[document.querySelector('#app-update-status').textContent, window.__laUpdateInstalled]")
            record("UI-app-update-waits-for-downloads", "PASS" if "идут загрузки" in refused[0] and refused[1] is False else "FAIL", refused[0])
            ctx.close()

            # ---------- 0.9.0: «Проверить приложение» (window flow; the stub answers instead of real checks) ----------
            for theme in ("wow-v2", "survival"):
                ctx, page = open_scenario("main", extra=f"&theme={theme}")
                page.evaluate("window.__laSlow = true; musicToggle.checked = false; musicToggle.dispatchEvent(new Event('change'))")
                settings_before = page.evaluate("localStorage.getItem(SETTINGS_KEY)")
                page.click("#open-selftest")
                opened = page.evaluate("document.querySelector('#selftest-dialog').open")
                page.wait_for_function("document.querySelectorAll('.selftest-row').length > 10", timeout=5000)
                page.wait_for_timeout(1500)
                page.screenshot(path=str(out / f"selftest_running_{theme}.png"))
                page.wait_for_function("!document.querySelector('#selftest-again').hidden", timeout=240000)
                st = page.evaluate("""() => ({
                    rows: [...document.querySelectorAll('.selftest-row')].map((r) => r.querySelector('.selftest-status').textContent),
                    summary: document.querySelector('#selftest-summary').textContent,
                    theme: document.documentElement.dataset.theme,
                    music: musicToggle.checked,
                    settings: localStorage.getItem(SETTINGS_KEY),
                    report: window.__laSelftestReport ? window.__laSelftestReport.text : '',
                    open: !document.querySelector('#selftest-open').hidden,
                    leftover: document.querySelectorAll('#tasks .task').length,
                })""")
                page.screenshot(path=str(out / f"selftest_done_{theme}.png"))
                statuses = set(st["rows"])
                ok = (opened and len(st["rows"]) >= 20 and statuses <= {"PASS", "FAIL", "BLOCKED", "NOT TESTED", "UNSUPPORTED"}
                      and st["summary"].startswith("Итого: PASS") and " FAIL 0," in st["summary"] and st["theme"] == theme and st["music"] is False
                      and st["settings"] == settings_before and "Итого: PASS" in st["report"] and st["open"] and st["leftover"] == 0
                      and "скачано и проверено 2" in st["report"])
                record(f"UI-selftest-flow-{theme}", "PASS" if ok else "FAIL",
                       f"проверок {len(st['rows'])}; {st['summary']}; тема {st['theme']}, музыка {st['music']}, настройки восстановлены: {st['settings'] == settings_before}, тестовых задач осталось {st['leftover']}")
                # Stop: the rest is NOT TESTED, the report is still written.
                page.click("#selftest-again")
                page.wait_for_function("document.querySelector('#selftest-current').textContent.includes('…')", timeout=5000)
                page.click("#selftest-stop")
                page.wait_for_function("!document.querySelector('#selftest-again').hidden", timeout=120000)
                summary = page.evaluate("document.querySelector('#selftest-summary').textContent")
                not_tested = int(summary.split("NOT TESTED ")[1].split(",")[0]) if "NOT TESTED " in summary else 0
                record(f"UI-selftest-stop-{theme}", "PASS" if not_tested >= 10 else "FAIL", summary)
                ctx.close()

            # Behaviour: window buttons, Instagram carousel, Reel, YouTube channel.
            ctx, page = open_scenario("main")
            for button, call in (("#window-minimize", "window.minimize"), ("#window-maximize", "window.toggleMaximize"), ("#window-close", "window.close")):
                page.click(button)
            page.wait_for_timeout(100)
            calls = [c["cmd"] for c in page.evaluate("window.__laCalls")]
            ok = all(c in calls for c in ("window.minimize", "window.toggleMaximize", "window.close"))
            drag = page.evaluate("document.querySelector('.titlebar').hasAttribute('data-tauri-drag-region')")
            record("UI-titlebar-buttons", "PASS" if ok and drag else "FAIL", "" if ok and drag else f"calls={calls} drag={drag}")
            ctx.close()

            ctx, page = open_scenario("dialog")
            page.mouse.click(page.viewport_size["width"] - 20, 15)          # «Закрыть» over the backdrop
            page.mouse.click(page.viewport_size["width"] - 112, 15)         # «Свернуть»
            page.mouse.move(300, 15); page.mouse.down(); page.mouse.up()    # drag area
            page.wait_for_timeout(100)
            calls = [c["cmd"] for c in page.evaluate("window.__laCalls")]
            ok = all(c in calls for c in ("window.close", "window.minimize", "window.startDragging"))
            record("UI-titlebar-under-modal-dialog", "PASS" if ok else "FAIL", "" if ok else f"calls={[c for c in calls if c.startswith('window')]}")
            ctx.close()

            for img in (False, True):
                case = "UI-carousel-img_index" if img else "UI-carousel-all-videos"
                ctx, page = open_scenario("carousel", extra="&img=4" if img else "")
                page.wait_for_selector("#playlist-dialog[open]", timeout=5000)
                boxes = page.evaluate("[...document.querySelectorAll('#playlist-list input')].map(b => ({v: +b.value, c: b.checked, d: b.disabled}))")
                meta = page.text_content("#playlist-meta")
                page.screenshot(path=str(out / f"carousel{'_img4' if img else ''}.png"))
                page.click("#playlist-download")
                page.wait_for_timeout(1500)
                downloads = [c["args"]["request"] for c in page.evaluate("window.__laCalls") if c["cmd"] == "download_video"]
                items = sorted(r.get("item") for r in downloads)
                want_checked = [4] if img else [2, 4]
                checked = [b["v"] for b in boxes if b["c"]]
                disabled = [b["v"] for b in boxes if b["d"]]
                ok = checked == want_checked and disabled == [1, 3] and items == want_checked and "фото пропущено: 2" in meta
                record(case, "PASS" if ok else "FAIL", f"выбрано {checked}, недоступно {disabled}, задачи {items}, «{meta}»")
                if not img:
                    page.screenshot(path=str(out / "carousel_queue.png"))
                ctx.close()

            ctx, page = open_scenario("main")
            page.fill("#video-url", "https://www.instagram.com/reel/C1abcDEF234/")
            page.click("#download-form button[type=submit]")
            page.wait_for_timeout(600)
            cmds = [c["cmd"] for c in page.evaluate("window.__laCalls")]
            record("UI-instagram-reel-direct", "PASS" if "inspect_post" not in cmds and "download_video" in cmds else "FAIL", ", ".join(c for c in cmds if c in ("inspect_post", "download_video")))
            ctx.close()
            ctx, page = open_scenario("main")
            page.fill("#video-url", "https://www.youtube.com/@mkbhd/videos")
            page.click("#download-form button[type=submit]")
            page.wait_for_timeout(600)
            opened = page.evaluate("document.querySelector('#playlist-dialog').open")
            cmds = [c["cmd"] for c in page.evaluate("window.__laCalls")]
            record("UI-youtube-channel-list", "PASS" if opened and "inspect_playlist" in cmds else "FAIL", f"диалог={opened}")
            ctx.close()

            # Contrast of error text (#FF6E6E) on the real backgrounds, measured from pixels.
            ctx, page = open_scenario("errors")
            page.wait_for_timeout(400)
            red_l = luminance((0xFF, 0x6E, 0x6E))
            from PIL import Image
            for selector, label in (("#url-error", "ошибка под полем ссылки"), ("#folder-error", "ошибка под папкой"), (".task-error", "ошибка в очереди"), ("#toast", "уведомление")):
                el = page.query_selector(selector)
                if not el or not el.is_visible():
                    record(f"UI-contrast-{selector}", "NOT TESTED", "элемент не показан")
                    continue
                box = el.bounding_box()
                # 1) the glyphs in pure green without shadow give the mask of text pixels;
                # 2) the same box with transparent text (its shadow kept) gives the background under them.
                page.evaluate("(s) => { const e = document.querySelector(s); e.dataset.c = e.style.color; e.dataset.t = e.style.textShadow; e.style.color = 'rgb(0,255,0)'; e.style.textShadow = 'none'; }", selector)
                mask_img = Image.open(__import__("io").BytesIO(page.screenshot(clip=box))).convert("RGB")
                page.evaluate("(s) => { const e = document.querySelector(s); e.style.color = 'transparent'; e.style.textShadow = e.dataset.t; }", selector)
                bg_img = Image.open(__import__("io").BytesIO(page.screenshot(clip=box))).convert("RGB")
                page.evaluate("(s) => { const e = document.querySelector(s); e.style.color = e.dataset.c; e.style.textShadow = e.dataset.t; }", selector)
                get = lambda i: list(i.get_flattened_data() if hasattr(i, "get_flattened_data") else i.getdata())
                under = [luminance(bg) for m, bg in zip(get(mask_img), get(bg_img)) if m[1] > 200 and m[0] < 90 and m[2] < 90]
                if not under:
                    record(f"UI-contrast-{selector}", "NOT TESTED", "не найдены пиксели текста")
                    continue
                under.sort()
                mean = sum(under) / len(under)
                p90 = under[int(len(under) * 0.9)]
                typical, worst = contrast(red_l, mean), contrast(red_l, p90)
                record(f"UI-contrast-{selector}", "PASS" if typical >= 4.5 else "FAIL", f"{label}: {typical:.2f}:1 под буквами в среднем, {worst:.2f}:1 на самых светлых 10 % ({len(under)} px)")
            ctx.close()

            # States page with every control state.
            ctx, page = page_for((1080, 1400), 1.0)
            page.goto(f"{base}/states.html")
            page.wait_for_timeout(800)
            page.screenshot(path=str(out / "states.png"), full_page=True)
            record("UI-states-page", "PASS" if not page.failed else "FAIL", "; ".join(page.failed[:4]))  # type: ignore[attr-defined]
            ctx.close()
            browser.close()
        server.shutdown()

    # Purple fringe check: strong magenta pixels in screenshots (the purple of icons is intentional).
    for shot in sorted(out.glob("*_100.png")):
        count = magenta_pixels(shot)
        record(f"UI-magenta-{shot.stem}", "PASS" if count < 40 else "FAIL", f"{count} ярко-пурпурных пикселей (половинный масштаб)")

    (out / "ui_results.json").write_text(json.dumps(results, ensure_ascii=False, indent=1), encoding="utf-8")
    failed = [r for r in results if r["status"] == "FAIL"]
    print(f"\nUI: PASS {sum(r['status'] == 'PASS' for r in results)}, FAIL {len(failed)}, NOT TESTED {sum(r['status'] == 'NOT TESTED' for r in results)}")
    return 1 if failed else 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path, default=ROOT / "tests" / "out" / "ui")
    parser.add_argument("--quick", action="store_true")
    a = parser.parse_args()
    sys.exit(run(a.out, a.quick))
