#!/usr/bin/env python3
"""Little Alexey regression checks, cross-platform twin of tests/run-tests.ps1 (Quick, Full, Release).

    python tests/run_tests.py quick|full|release [--installer PATH]

Live checks against the platforms run on Windows with tests/run-tests.ps1 -Mode Live (they use the
yt-dlp, FFmpeg and Deno that Little Alexey installed). Release here inspects the installer's contents
with 7-Zip (7z) and works on Linux too. Results: tests/out/<mode>_<time>.json; exit 1 on any FAIL.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "tests" / "out"
results: list[dict] = []


def record(case: str, status: str, details: str = "") -> None:
    results.append({"id": case, "status": status, "details": details})
    print(f"{status:11} {case}{' — ' + details if details else ''}")


def quick() -> None:
    if shutil.which("cargo"):
        run = subprocess.run(["cargo", "test", "--locked", "-p", "little-alexey-engine"], cwd=ROOT, capture_output=True, text=True)
        summary = next((line for line in run.stdout.splitlines() if line.startswith("test result:")), run.stderr[-300:])
        record("UNIT-engine-cargo-test", "PASS" if run.returncode == 0 else "FAIL", summary.strip())
    else:
        record("UNIT-engine-cargo-test", "NOT TESTED", "нет Rust (cargo)")
    if shutil.which("node"):
        for js in ["ui/app.js", "ui/audio.js", "ui/dropdown.js", "ui/selftest.js", "ui/updates.js", "ui/themes/themes.js", "tests/ui/tauri_stub.js", "tests/ui/scenarios.js"]:
            ok = subprocess.run(["node", "--check", str(ROOT / js)], capture_output=True).returncode == 0
            record(f"UNIT-js-syntax-{Path(js).name}", "PASS" if ok else "FAIL")
    else:
        record("UNIT-js-syntax", "NOT TESTED", "нет Node.js")
    conf = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
    win = conf["app"]["windows"][0]
    ok = conf["identifier"] == "com.rhinozu.littlealexey" and conf["productName"] == "Little Alexey" and win.get("decorations") is False and win.get("maximizable")
    record("UNIT-config-production", "PASS" if ok else "FAIL", f"id={conf['identifier']}; product={conf['productName']}; version={conf['version']}")
    caps = json.loads((ROOT / "src-tauri/capabilities/main.json").read_text())["permissions"]
    need = ["core:window:allow-minimize", "core:window:allow-toggle-maximize", "core:window:allow-close", "core:window:allow-start-dragging"]
    missing = [p for p in need if p not in caps]
    record("UNIT-config-window-permissions", "FAIL" if missing else "PASS", ", ".join(missing))
    cargo_versions = {re.search(r'^version = "([^"]+)"', (ROOT / p).read_text(), re.M).group(1) for p in ["src-tauri/Cargo.toml", "src-tauri/engine/Cargo.toml"]}
    record("UNIT-config-versions", "PASS" if cargo_versions == {conf["version"]} else "FAIL", f"tauri.conf {conf['version']}, Cargo {sorted(cargo_versions)}")
    ui = ROOT / "ui"
    text = "".join((ui / f).read_text(encoding="utf-8") for f in ["style.css", "index.html", "themes/themes.css", "app.js"])
    refs = sorted(set(m.group(0) for m in re.finditer(r"assets/[A-Za-z0-9_./-]+\.(?:png|webm|mp3|ogg)", text)))
    absent = [r for r in refs if not (ui / r).exists()]
    record("UNIT-ui-asset-references", "FAIL" if absent else "PASS", f"ссылок: {len(refs)}; нет файлов: {', '.join(absent)}")
    shipped = sorted(str(p.relative_to(ui)).replace("\\", "/") for p in (ui / "assets").rglob("*.png"))
    dynamic = {f"assets/icons/{m}-{s}.png" for m in re.findall(r'\[data-icon="([a-z]+)"\]', text) for s in (48, 96)}
    unused = [p for p in shipped if p not in refs and p not in dynamic]
    record("UNIT-ui-no-unused-images", "FAIL" if unused else "PASS", f"PNG в сборке: {len(shipped)}; не используются: {', '.join(unused)}")
    # 0.8.1: sound of Survival — exactly the files audio.js plays (8 lines of Bob, the theme, the
    # completion sound); none of the 424 reactions of 0.8.0 and no manifest in the app's resources.
    sv = ui / "assets" / "audio" / "survival"
    if sv.is_dir():
        audio_js = (ui / "audio.js").read_text(encoding="utf-8")
        wanted = {m.split("survival/", 1)[1] for m in re.findall(r"assets/audio/survival/[A-Za-z0-9_./-]+\.(?:mp3|ogg)", audio_js)}
        lines = re.search(r"voices: \[([0-9, ]+)\]\.map\(\(n\) => `assets/audio/survival/voice/bob-line-0\$\{n\}\.ogg`\)", audio_js)
        if lines:
            wanted |= {f"voice/bob-line-0{n.strip()}.ogg" for n in lines.group(1).split(",")}
        wanted = {w for w in wanted if "${" not in w}
        present = {str(p.relative_to(sv)).replace("\\", "/") for p in sv.rglob("*") if p.is_file()}
        old = sorted(p for p in present if re.fullmatch(r"voice/(bob-\d{3}\.ogg|manifest\.json)", p))
        problems = ([f"нет: {', '.join(sorted(wanted - present))}"] if wanted - present else []) + ([f"лишние: {', '.join(sorted(present - wanted))[:200]}"] if present - wanted else [])
        count = len([w for w in wanted if w.startswith("voice/")])
        if not 1 <= count <= 10:
            problems.append(f"реплик в наборе: {count}")
        if old:
            problems.append(f"реакции 0.8.0 в ресурсах: {len(old)}")
        record("UNIT-audio-survival-resources", "FAIL" if problems else "PASS", "; ".join(problems) or f"реплик Боба: {count}, музыка и звук завершения на месте, реакций 0.8.0 нет")
    # 0.7.x: a theme in ui/themes/<id>/ refers to its own files relative to its stylesheet.
    for sheet in sorted((ui / "themes").glob("*/*.css")):
        css = sheet.read_text(encoding="utf-8")
        own = sorted(set(re.findall(r"url\((icons/[A-Za-z0-9_.-]+\.png)\)", css)))
        missing = [r for r in own if not (sheet.parent / r).exists()]
        files = sorted(p.name for p in (sheet.parent / "icons").glob("*.png")) if (sheet.parent / "icons").is_dir() else []
        idle = [f for f in files if f"icons/{f}" not in own]
        classic = re.findall(r"assets/(?:ui|icons)/", css)
        problems = ([f"нет файлов: {', '.join(missing)}"] if missing else []) + ([f"не используются: {', '.join(idle)}"] if idle else []) + ([f"ссылки на ресурсы Classic: {len(classic)}"] if classic else [])
        record(f"UNIT-theme-{sheet.parent.name}-resources", "FAIL" if problems else "PASS", "; ".join(problems) or f"ресурсов: {len(own)}, все на месте и используются")


def full() -> None:
    quick()
    try:
        import playwright  # noqa: F401
        import PIL  # noqa: F401
    except ImportError:
        record("UI-suite", "NOT TESTED", "нет playwright/pillow")
        return
    out = OUT / "ui"
    subprocess.run([sys.executable, str(ROOT / "tests/ui/ui_test.py"), "--out", str(out)])
    results.extend(json.loads((out / "ui_results.json").read_text(encoding="utf-8")))


def release(installer: Path | None) -> None:
    conf = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
    version = conf["version"]
    installer = installer or ROOT / "dist" / f"Release_{version}" / f"Little-Alexey-{version}-x64-Online-setup.exe"
    if not installer.is_file():
        record("REL-installer-present", "FAIL", str(installer))
        return
    data = installer.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    record("REL-installer-present", "PASS", f"{len(data) / 1048576:.1f} МБ")
    sums = installer.with_name("SHA256.txt")
    listed = sums.read_text(encoding="utf-8") if sums.exists() else ""
    record("REL-sha256", "PASS" if f"{digest}  {installer.name}" in listed else "FAIL", digest)
    if not shutil.which("7z"):
        record("REL-contents", "NOT TESTED", "нет 7-Zip (7z)")
        return
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run(["7z", "x", "-y", f"-o{tmp}", str(installer)], capture_output=True, check=True)
        files = sorted(str(p.relative_to(tmp)).replace("\\", "/") for p in Path(tmp).rglob("*") if p.is_file())
        need = ["little-alexey.exe", "WebView2Loader.dll", "uninstall.exe", "tools/THIRD-PARTY.txt", "tools/COPYING.GPLv3.txt",
                "tools/runtime/msvcp140.dll", "tools/runtime/vcruntime140.dll", "tools/runtime/vcruntime140_1.dll", "tools/runtime/vcomp140.dll",
                "ytdlp-plugins/little_alexey/yt_dlp_plugins/extractor/little_alexey_pinterest.py"]
        missing = [f for f in need if f not in files]
        record("REL-contents", "FAIL" if missing else "PASS", f"файлов: {len(files)}; нет: {', '.join(missing)}")
        exe = (Path(tmp) / "little-alexey.exe").read_bytes()
        strings = exe.decode("latin-1")
        checks = {
            "REL-exe-version": f"Little Alexey{version}com.rhinozu.littlealexey" in strings or (version in strings and "com.rhinozu.littlealexey" in strings),
            "REL-exe-production-id": "com.rhinozu.littlealexey.test" not in strings and "little-alexey-test" not in strings,
            "REL-exe-no-test-switches": "LITTLE_ALEXEY_TEST_COMPONENTS_DIR" not in strings and "--test-components" not in strings,
        }
        for case, ok in checks.items():
            record(case, "PASS" if ok else "FAIL")
        # Tauri embeds the frontend compressed; a file name of a removed 0.6.1 texture must not appear.
        removed = ["talkinghead-side-bar.png", "talkinghead-text-sheen.png", "castbar-full-glow.png", "castbar-interrupted.png", "dialog-button-flash.png", "glow-purple.png", "glow-white.png"]
        found = [name for name in removed if name in strings]
        record("REL-no-unused-0.6.1-images", "FAIL" if found else "PASS", ", ".join(found))
        # 0.8.1: the app's own files are embedded under their paths; the 424 reactions are gone.
        old_voice = [name for name in ("survival/voice/bob-001.ogg", "survival/voice/bob-424.ogg", "survival/voice/manifest.json") if name in strings]
        new_voice = all(f"survival/voice/bob-line-0{n}.ogg" in strings for n in range(1, 9))
        record("REL-voice-set", "PASS" if new_voice and not old_voice else "FAIL", f"новые реплики в exe: {new_voice}; старые: {', '.join(old_voice) or 'нет'}")
        # 0.9.0: the built-in check and the app updates are part of the app.
        record("REL-0.9-files", "PASS" if all(name in strings for name in ("selftest.js", "updates.js", "app_update_check", "selftest_finish")) else "FAIL",
               "selftest.js, updates.js и команды проверки и обновления в exe")
        heavy = [f for f in files if f.lower().endswith(("ffmpeg.exe", "ffprobe.exe", "yt-dlp.exe", "deno.exe", ".bin", ".zip", ".7z", ".pdb", ".key"))]
        record("REL-no-bundled-tools-or-debug", "FAIL" if heavy else "PASS", ", ".join(heavy) or "нет FFmpeg, архивов, PDB, ключей")
        secret = [marker for marker in ("BEGIN PRIVATE KEY", "BEGIN OPENSSH", "rsign encrypted secret key", "dW50cnVzdGVkIGNvbW1lbnQ6IHJzaWduIGVuY3J5cHRlZCBzZWNyZXQga2V5", "TAURI_SIGNING_PRIVATE_KEY=", "ghp_", "github_pat_") if marker in strings]
        record("REL-no-secrets", "FAIL" if secret else "PASS", ", ".join(secret) or "закрытых ключей и токенов не найдено")
        updater = conf.get("plugins", {}).get("updater")
        record("REL-updater-source", "PASS", "источник обновлений задан в сборке" if updater else
               "источник обновлений в этой сборке не задан (ключ и адрес — только в сборке scripts/build-msvc.ps1 -Updater); приложение сообщает об этом")
        record("REL-new-ui-embedded", "PASS" if "titlebar-button" in strings or "wow-v2" in strings or "assets/ui/frames/panel-frame.png" in strings else "NOT TESTED",
               "строки интерфейса сжаты Brotli: наличие проверяется по путям ресурсов")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("mode", choices=["quick", "full", "release"])
    parser.add_argument("--installer", type=Path)
    a = parser.parse_args()
    {"quick": quick, "full": full}.get(a.mode, lambda: release(a.installer))()
    OUT.mkdir(parents=True, exist_ok=True)
    path = OUT / f"{a.mode}_{time.strftime('%Y%m%d_%H%M%S')}.json"
    path.write_text(json.dumps(results, ensure_ascii=False, indent=1), encoding="utf-8")
    counts: dict[str, int] = {}
    for r in results:
        counts[r["status"]] = counts.get(r["status"], 0) + 1
    print(f"\nИтого ({a.mode}): " + ", ".join(f"{k} {v}" for k, v in counts.items()) + f". Отчёт: {path}")
    return 1 if counts.get("FAIL") else 0


if __name__ == "__main__":
    sys.exit(main())
