#!/usr/bin/env python3
"""Little Alexey — audio memory/CPU bench in Chromium (Playwright, the test stub instead of Tauri).

NOT a Windows/WebView2 measurement: it runs the same UI files in Playwright's Chromium on the build
machine (Linux) so that two versions of ui/audio.js can be compared under identical conditions. The
numbers on Windows are taken by tests/perf/measure-audio.ps1 with the installed application.

    python tests/perf/audio_bench.py --label 0.8.1 [--audio-js OLD/audio.js] [--long 600] --out DIR

Measures the whole browser process tree (USS = private memory, RSS), CPU time of the tree, the
number of processes and what the audio controller reports (decoded audio buffers, Blobs, decks).
"""
from __future__ import annotations

import argparse
import json
import shutil
import sys
import tempfile
import time
from pathlib import Path

import psutil
from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "ui"))
import ui_test  # noqa: E402  (prepare() and serve() of the UI tests)

# Counts every AudioBuffer decodeAudioData returns (bytes of float samples), for both versions.
HOOK = """
(() => {
  window.__decoded = { count: 0, bytes: 0 };
  const C = window.AudioContext || window.webkitAudioContext;
  if (!C) return;
  const original = C.prototype.decodeAudioData;
  C.prototype.decodeAudioData = function (data, ...rest) {
    return original.call(this, data, ...rest).then((buffer) => {
      window.__decoded.count += 1;
      window.__decoded.bytes += buffer.length * buffer.numberOfChannels * 4;
      return buffer;
    });
  };
})();
"""


def tree(marker: str) -> list[psutil.Process]:
    roots = [p for p in psutil.process_iter(["cmdline"]) if p.info["cmdline"] and any(marker in a for a in p.info["cmdline"]) and "--type=" not in " ".join(p.info["cmdline"])]
    procs = []
    for root in roots:
        procs.append(root)
        procs.extend(root.children(recursive=True))
    return procs


class Sampler:
    def __init__(self, marker: str) -> None:
        self.marker = marker
        self.last = None

    def cpu_total(self, procs) -> float:
        total = 0.0
        for p in procs:
            try:
                t = p.cpu_times()
                total += t.user + t.system
            except psutil.Error:
                pass
        return total

    def sample(self) -> dict:
        procs = tree(self.marker)
        uss = rss = 0
        for p in procs:
            try:
                info = p.memory_full_info()
                uss += info.uss
                rss += info.rss
            except psutil.Error:
                pass
        now = time.monotonic()
        cpu = self.cpu_total(procs)
        pct = None
        if self.last:
            pct = 100.0 * (cpu - self.last[1]) / max(1e-6, now - self.last[0])
        self.last = (now, cpu)
        return {"uss_mb": round(uss / 2**20, 1), "rss_mb": round(rss / 2**20, 1), "processes": len(procs), "cpu_pct_one_core": None if pct is None else round(pct, 1)}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--label", required=True)
    ap.add_argument("--audio-js", type=Path, help="replace ui/audio.js with this file (an older version)")
    ap.add_argument("--long", type=int, default=600, help="seconds of continuous Survival music")
    ap.add_argument("--out", type=Path, required=True)
    args = ap.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    report: dict = {"label": args.label, "engine": "Playwright Chromium (Linux), not WebView2", "phases": []}

    with tempfile.TemporaryDirectory() as tmp_name:
        tmp = Path(tmp_name)
        site = ui_test.prepare(tmp)
        if args.audio_js:
            shutil.copy(args.audio_js, site / "audio.js")
        server, port = ui_test.serve(site)
        base = f"http://127.0.0.1:{port}"
        profile = tmp / f"bench-profile-{args.label}"
        marker = str(profile)
        with sync_playwright() as pw:
            ctx = pw.chromium.launch_persistent_context(str(profile), args=["--autoplay-policy=no-user-gesture-required"], viewport={"width": 1080, "height": 730}, locale="ru-RU")
            page = ctx.pages[0] if ctx.pages else ctx.new_page()
            page.add_init_script(HOOK)
            errors: list[str] = []
            page.on("pageerror", lambda exc: errors.append(str(exc)))
            sampler = Sampler(marker)

            def audio_state():
                return page.evaluate("({ state: LittleAlexeyAudio.state(), decoded: window.__decoded })")

            def settle(seconds: float, name: str, extra: dict | None = None):
                sampler.sample()
                samples = []
                end = time.monotonic() + seconds
                while time.monotonic() < end:
                    time.sleep(min(2.0, max(0.1, end - time.monotonic())))
                    samples.append(sampler.sample())
                st = audio_state()
                phase = {
                    "phase": name,
                    "seconds": seconds,
                    "uss_mb_end": samples[-1]["uss_mb"],
                    "uss_mb_max": max(s["uss_mb"] for s in samples),
                    "rss_mb_end": samples[-1]["rss_mb"],
                    "processes": samples[-1]["processes"],
                    "cpu_pct_one_core_avg": round(sum(s["cpu_pct_one_core"] or 0 for s in samples) / len(samples), 1),
                    "music": {k: st["state"]["music"].get(k) for k in ("wanted", "playing", "decks", "buffers", "blobs", "blobBytes")},
                    "memory": st["state"].get("memory"),
                    "decoded_total_mb": round(st["decoded"]["bytes"] / 2**20, 1),
                    "decoded_count": st["decoded"]["count"],
                }
                if extra:
                    phase.update(extra)
                report["phases"].append(phase)
                print(json.dumps(phase, ensure_ascii=False), flush=True)
                return samples

            def set_music(on: bool):
                page.evaluate(f"musicToggle.checked = {'true' if on else 'false'}; musicToggle.dispatchEvent(new Event('change'))")

            page.goto(f"{base}/index.html#scenario=main&theme=wow-v2")
            page.wait_for_function("document.documentElement.dataset.scenarioReady === 'true'", timeout=15000)
            set_music(False)
            settle(15, "classic-music-off")
            set_music(True)
            settle(30, "classic-music-on")
            set_music(False)
            page.evaluate("applyTheme('survival')")
            settle(15, "survival-music-off")
            set_music(True)
            settle(30, "survival-music-on")

            # Long playback: memory every 2 s, summarised per minute.
            samples = settle(args.long, f"survival-music-{args.long}s")
            per_minute = [samples[i]["uss_mb"] for i in range(0, len(samples), 30)]
            report["phases"][-1]["uss_mb_per_minute"] = per_minute

            # 20 theme switches with music on (each waits for the new music to start).
            for i in range(20):
                page.evaluate(f"applyTheme('{'wow-v2' if i % 2 == 0 else 'survival'}')")
                page.wait_for_timeout(1500)
            settle(20, "after-20-theme-switches", {"theme": audio_state()["state"]["theme"]})

            # 30 × music off/on.
            for _ in range(30):
                set_music(False)
                page.wait_for_timeout(900)
                set_music(True)
                page.wait_for_timeout(900)
            settle(20, "after-30-music-toggles")

            # 50 voice lines.
            for _ in range(50):
                page.evaluate("LittleAlexeyAudio.playVoice()")
                page.wait_for_timeout(700)
            settle(20, "after-50-voice-lines")

            set_music(False)
            settle(20, "music-off-at-end")
            report["errors"] = errors
            ctx.close()
        server.shutdown()

    (args.out / f"audio_bench_{args.label}.json").write_text(json.dumps(report, ensure_ascii=False, indent=1), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
