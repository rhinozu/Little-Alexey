# 0.8.1 — изменённые файлы и резервная копия

Резервная копия до изменений: `backups\before-0.8.1-20261217-1145.zip`. В ней версии с вашего компьютера: `ui/audio.js`, `ui/app.js`, `tauri.conf.json`, оба `Cargo.toml`, `Cargo.lock`, `tests/ui/ui_test.py`, `tauri_stub.js`, `tests/run_tests.py`, `tests/check-syntax.ps1`, `CLAUDE_HANDOFF.md`, `scripts/THIRD-PARTY.txt`, `scripts/survival_audio.py` и старый `voice/manifest.json`.

## Изменены
- `ui/audio.js` — потоковая музыка, повторно используемые плееры, короткие звуки распаковываются по требованию, новый набор реплик.
- `src-tauri/tauri.conf.json` — версия 0.8.1, CSP `media-src 'self' blob:`.
- `src-tauri/Cargo.toml`, `src-tauri/engine/Cargo.toml`, `Cargo.lock` — версия 0.8.1.
- `scripts/THIRD-PARTY.txt` (и `tools/THIRD-PARTY.txt` в установщике) — раздел 6 о новом наборе реплик.
- `scripts/survival_audio.py` — реакции 0.8.0 теперь пишет в архив, а не в `ui/`.
- `tests/ui/ui_test.py`, `tests/run_tests.py`, `tests/check-syntax.ps1` — проверки 0.8.1.
- `CLAUDE_HANDOFF.md` — раздел 0.8.1.

- `src-tauri/ytdlp-plugins/little_alexey/yt_dlp_plugins/extractor/little_alexey_pinterest.py`, `scripts/tests/test_pinterest_plugin.py` — размер кадра MP4 по HLS-сетке (копия до изменения: `backups\before-0.8.1-pinterest-20261217-1325.zip`).

## Новые
- `ui/assets/audio/survival/voice/bob-line-01…08.ogg`
- `scripts/survival_voice_select.py`, `scripts/cleanup-0.8.1.ps1`
- `tests/perf/audio_bench.py`, `tests/perf/measure-audio.ps1`, `tests/check-0.8.1.ps1`
- `design/Audio_Survival/voice_lines_0.8.1.json`
- `reports/0.8.1/*`, `dist/Release_0.8.1/*`

## Убраны из ресурсов приложения
- `ui/assets/audio/survival/voice/bob-001…424.ogg` и `manifest.json` → `design\Audio_Survival\archive\voice-0.8.0\` (переносит `scripts\cleanup-0.8.1.ps1`).

`app.js`, дизайн, иконки, аватар, движок загрузок и Theme Builder / Redesign_Kit не менялись.
