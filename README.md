# Little Alexey 0.9.0

[![Windows installer](https://github.com/rhinozu/Little-Alexey/actions/workflows/windows.yml/badge.svg)](https://github.com/rhinozu/Little-Alexey/actions/workflows/windows.yml)

Приложение для Windows 10/11 x64 на Rust и Tauri 2 с русским интерфейсом: скачивает видео и звук с YouTube, Instagram, Pinterest и VK Видео, сохраняет субтитры и распознаёт речь прямо на компьютере (whisper.cpp). Без рекламы, без регистрации, ничего не отправляет автору.

## Установка
1. Скачайте `Little-Alexey-0.9.0-x64-Online-setup.exe` (≈16 МБ) со страницы Releases и, по желанию, сверьте SHA-256 со строкой из `SHA256.txt`:
   `Get-FileHash .\Little-Alexey-0.9.0-x64-Online-setup.exe`
2. Запустите. Права администратора не нужны, программа ставится в `%LOCALAPPDATA%\Little Alexey`. Установщик не подписан цифровой подписью, поэтому Windows может показать окно SmartScreen: «Подробнее» → «Выполнить в любом случае».
3. При первом запуске окно «Подготовка компонентов» скачает yt-dlp, FFmpeg, Deno, whisper.cpp и модель распознавания (≈300 МБ) с их официальных страниц.
4. Обновление: новую версию ставьте поверх старой — настройки, история и компоненты сохраняются.

Стабильная сборка 0.9.0 (GNU): 16 699 929 байт, SHA-256 `986073f1a47ef6f518e0125f5ce2bd938d7d2296773b7bf3f56dcc28a1dfc723`.

## Возможности
- Видео (MP4, MKV, WebM, MOV, исходный формат) и звук (MP3, M4A, WAV, FLAC, Opus, OGG, исходный) с выбором качества; строгий предел разрешения; HDR по желанию.
- YouTube (видео, Shorts, плейлисты и каналы до 500 видео), Instagram (Reels, карусели с выбором по `img_index`, копирование текста публикации), Pinterest (видеопины и карусели), VK Видео (видео и клипы).
- Пакетная вставка: несколько ссылок → список с пометкой неподдерживаемых, удаление по одной, «Скачать все (N)». Очередь, отмена (×) и повтор (↻) каждой задачи.
- Субтитры: готовые SRT или распознавание речи Whisper (модель ggml-base).
- Компоненты yt-dlp, FFmpeg/FFprobe, Deno, whisper.cpp и модель ставятся и обновляются сами (ниже).
- «Проверить приложение»: автоматическая проверка с реальными небольшими загрузками, итог PASS/FAIL/BLOCKED/NOT TESTED/UNSUPPORTED и диагностический ZIP. «Журнал» и «Отчёт» — локальные, без ссылок на видео, паролей и cookies.
- Темы Classic (`wow-v2`) и Survival со своим звуком: музыка, голосовые реакции аватара, звук завершения; анимированный аватар «Алексей». Три места под будущие темы.

## Компоненты: установка и обновление
- Первый запуск: окно «Подготовка компонентов» ставит всё, включая Whisper и модель (≈300 МБ), до трёх загрузок одновременно, с докачкой после обрыва или закрытия приложения.
- Каждый запуск: тихая проверка обновлений, не мешает загрузкам; «Проверить компоненты» — то же вручную. Без сети работает то, что установлено.
- Берутся последние стабильные выпуски с официальных страниц: yt-dlp, FFmpeg-Builds (`win64-lgpl-shared`), Deno, whisper.cpp — сборка, указанная в описании стабильного выпуска (`Nightly build: bNNNN`), модель — с Hugging Face (обновляется только при смене официального SHA-256).
- Перед заменой: временная папка, контрольная сумма (разработчика, если он её публикует, иначе сведения GitHub — источник пишется в отчёт как `developer`/`github`/`pinned`), пробный запуск. Неудачное обновление оставляет прежнюю версию; версия старше установленной или проверенной не ставится; занятые задачей компоненты не заменяются.
- Если актуальную версию получить нельзя, а компонента нет, ставится проверенная версия (её же можно взять из зеркала Yandex — только при точном совпадении версии и SHA-256). У FFmpeg резервного источника нет.
- Данные: `%LOCALAPPDATA%\com.rhinozu.littlealexey\` (`components\<имя>\asset-*` + `active.json`, `models`, `logs`, `selftest`).

## Структура
| Путь | Что |
|---|---|
| `ui/` | интерфейс: `index.html`, `app.js` (логика окна, очередь, пакет ссылок), `audio.js` (звук по темам), `selftest.js`, `updates.js`, `dropdown.js`, `style.css` (Classic), `themes/` (реестр тем, Survival), `assets/` (графика, звук, аватар) |
| `src-tauri/src/main.rs` | команды Tauri |
| `src-tauri/engine/src/` | движок: `lib.rs` (загрузка), `components.rs`, `model.rs`, `net.rs`, `formats.rs`, `media.rs`, `playlist.rs`, `cancel.rs`/`process.rs`, `diagnostics.rs`/`monitor.rs`/`report.rs`, `selftest.rs`, `proxy.rs` |
| `src-tauri/ytdlp-plugins/` | плагин yt-dlp для Pinterest |
| `src-tauri/tools/` | VC++ runtime для whisper.cpp и уведомления (готовит `scripts/prepare-windows-tools.ps1` на Windows) |
| `tests/` | `run_tests.py`, `ui/ui_test.py` (Playwright + заглушка Tauri), `run-tests.ps1`, `check-syntax.ps1`, `perf/` |
| `scripts/` | `prepare-windows-tools.ps1`, `cleanup-0.9.0.ps1`, `measure-load.ps1`, `survival_*.py` (сборка ресурсов Survival), `THIRD-PARTY.txt` |
| `design/` | Theme Builder, Redesign_Kit, UI Kit, исходники графики и звука (в установщик не входят) |
| `reports/0.9.0/` | результаты проверок, изменения, ограничения; `reports/0.8.1/` — предыдущая версия |
| `dist/Release_*` | финальные установщики 0.6.1–0.9.0; `old/` — архив; `backups/` — резервные копии |

## Сборка рабочей GNU-версии
Так собрана утверждённая 0.9.0: кросс-компиляция в Linux (Debian/Ubuntu) с MinGW.
1. Нужны: Rust (stable) и цель `x86_64-pc-windows-gnu` (`rustup target add x86_64-pc-windows-gnu`; без rustup — `RUSTC_BOOTSTRAP=1 CARGO_UNSTABLE_BUILD_STD=std,panic_abort` и `rust-src`), `mingw-w64`, `nsis`, Node.js, Python 3 с `p7zip-full` для проверок. `src-tauri/tools/` перенести с Windows (готовит `prepare-windows-tools.ps1`).
2. Переменные: `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc`, `CC_x86_64_pc_windows_gnu`, `CXX_…`, `AR_…`, `RC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-windres`.
3. Сборка:
   ```bash
   LITTLE_ALEXEY_BUILD=0.9.0-gnu cargo build --locked --release --target x86_64-pc-windows-gnu -p little-alexey
   x86_64-w64-mingw32-strip --strip-unneeded target/x86_64-pc-windows-gnu/release/little-alexey.exe   # копию с символами сохранить
   cp src-tauri/Cargo.toml /tmp/Cargo.toml.bak
   (cd src-tauri && npx --yes @tauri-apps/cli@2.13.1 bundle --ci --target x86_64-pc-windows-gnu)
   cp /tmp/Cargo.toml.bak src-tauri/Cargo.toml          # Tauri CLI переписывает Cargo.toml
   python3 tests/run_tests.py release                   # состав, версия, отсутствие ключей и компонентов
   ```
   Установщик: `target/x86_64-pc-windows-gnu/release/bundle/nsis/Little Alexey_0.9.0_x64-setup.exe` → переименовать в `Little-Alexey-<версия>-x64-Online-setup.exe`, записать SHA256.txt.

## Новая тема
1. Стиль и ресурсы — `ui/themes/<id>/` (полный стиль, как `themes/survival/survival.css`; правила тем не смешивать).
2. `index.html`: `<link rel="stylesheet" href="themes/<id>/<id>.css" data-skin="<id>" media="not all">`.
3. `ui/themes/themes.js`: заменить один из `theme-03…05` записью `{ id, name, ready: true, note }`; id хранится в настройках и не меняется.
4. Звук (необязательно): набор в `SETS` в `ui/audio.js` (музыка, реплики, звук завершения), иначе тема без своего звука.
5. Проверки: добавить id в циклы тем `tests/ui/ui_test.py`, прогнать `python tests/ui/ui_test.py`; превью — `python tests/ui/build_preview.py preview/themes`. Графику удобно готовить в `design/Theme_Builder`.

## Тесты
`python tests/run_tests.py quick|release`, `python tests/ui/ui_test.py [--quick]`, `cargo test --locked -p little-alexey-engine`, `PYTHONPATH=<yt-dlp>/src python scripts/tests/test_pinterest_plugin.py`; на Windows — `tests\check-syntax.ps1` и кнопка «Проверить приложение». Результаты — `reports/0.9.0/TEST_REPORT.md`.

## Отложено: MSVC и автообновление приложения
Код обновления приложения (Tauri updater, `ui/updates.js`, команды `app_update_*`) остаётся в исходниках, но в GNU-сборке источник не задан — приложение честно пишет «источник обновлений не настроен» и ничего не скачивает. Материалы (сборочный сценарий MSVC, проверка подписи, изолированная проверка обновления, инструкция публикации) — в `old\msvc-app-updates-0.9.0\`, состояние — в `CLAUDE_HANDOFF.md`.

## Сторонние материалы
- **Графика** тем Classic и Survival, значки, аватар «Алексей», логотип — собственные генерации и работа автора.
- **Музыка, голос и звуки** взяты из общедоступных источников: Classic — из World of Warcraft (Blizzard Entertainment), Survival — из Project Zomboid (The Indie Stone). Права на них принадлежат их правообладателям; лицензия проекта на них не распространяется.
- **Программы**, которые приложение скачивает (yt-dlp, FFmpeg, Deno, whisper.cpp, модель Whisper), распространяются их авторами по собственным лицензиям — `scripts/THIRD-PARTY.txt`.
- Little Alexey не связан с Blizzard Entertainment, The Indie Stone, Google (YouTube), Meta (Instagram), Pinterest, VK и Microsoft и не одобрен ими. Названия и значки площадок — товарные знаки их владельцев.

## Ответственность
Скачивайте только то, на что у вас есть право: собственные ролики, материалы со свободной лицензией или для личного просмотра там, где это разрешено. Соблюдайте правила площадок и авторские права. Приложение не обходит DRM, авторизацию и ограничения доступа. Программа предоставляется «как есть», без гарантий.

## Лицензия
Исходный код — [MIT](LICENSE). Лицензия касается кода; на музыку и звуки из раздела «Сторонние материалы» она не распространяется.
