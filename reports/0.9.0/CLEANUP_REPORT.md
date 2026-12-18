# Наведение порядка в проекте 0.9.0

Один сценарий `scripts\cleanup-0.9.0.ps1` (заменяет cleanup-0.7.0, cleanup-0.8.0, cleanup-0.8.1): точный список, без шаблонов, ничего не удаляет, журнал `old\CLEANUP_0.9.0_LOG.csv`, возврат — `-Restore`, предпросмотр — `-WhatIf`. Резервная копия всех изменяемых файлов до этого этапа: `backups\before-0.9.0-finalize-*.zip`.

| Куда (old\…) | Что | Почему |
|---|---|---|
| resources\0.6.1 | 7 текстур ui\assets\ui (castbar-full-glow, glow-purple и др.) | не используются с 0.7.0 |
| voice\0.8.0 | 424 реакции Боба bob-001…424.ogg + manifest.json | в 0.8.1 заменены 8 утверждёнными bob-line-01…08 (остаются) |
| icons\survival-v1 | 14 иконок первой версии Survival | заменены <имя>-16/-32/-64.png |
| scripts\0.6-0.8 | build-release.ps1 (сборка 0.6.0 с Offline), cleanup-0.7.0/0.8.0/0.8.1, cleanup-survival-icons-v1 (удалял безвозвратно), tests\check-0.8.0/0.8.1.ps1, tauri.offline.conf.json, install-offline.nsh | заменены build-msvc.ps1, cleanup-0.9.0.ps1 и «Проверить приложение»; Offline не собирается |
| builds\0.7.0 | 2 промежуточные сборки 0.7.0 из backups\ (≈23 МБ) | финальная — dist\Release_0.7.0 |
| reports | reports\0.5.0, 0.6.0, 0.7.0, 0.7.x, 0.8.0 | история; актуальны 0.8.1 и 0.9.0 |
| temp | preview\ (снимок интерфейса 0.8.0 со старыми иконками), Claude outputs\, 7 старых результатов tests\out | пересоздаются или рабочие |

**Остаются:** исходники 0.9.0, ui\ (утверждённые ресурсы Classic и Survival, 8 реплик Боба), design\ (Theme Builder, Redesign_Kit, исходники графики и звука), _alexey\, Yandex_Storage\, dist\Release_* (финальные установщики 0.6.1–0.9.0), backups\, лицензии и THIRD-PARTY, действующие сценарии (build-msvc, prepare-windows-tools, cleanup-0.9.0, test-update-local, measure-load, survival_*.py), тесты.

**Сборка:** в установщик попадает только ui\ (frontendDist) и перечисленные ресурсы src-tauri; old\, design\, backups\, dist\ туда не попадают и исключены из git (.gitignore). `build-msvc.ps1` не соберёт выпуск, пока в ui\ лежат старые реплики, и проверяет, что в установщике нет скачиваемых компонентов и отладочных файлов.

**Выполнено владельцем (17.12.2026):** перенесено 471 объект, 76,5 МБ (журнал `old\CLEANUP_0.9.0_LOG.csv`): resources 7, voice 425, icons 14, scripts 9, builds 2, reports 5 папок, temp 9.

**Второй проход (завершение 0.9.0):** тот же сценарий переносит в `old\msvc-app-updates-0.9.0\` отложенные материалы MSVC и обновления приложения: `scripts\build-msvc.ps1`, `scripts\test-update-local.ps1`, `scripts\sigcheck\`, `tests\updater\`, `reports\0.9.0\UPDATES.md`, `.github\workflows\windows.yml`. Уже перенесённое пропускается; вернуть — `-Restore -Category msvc-app-updates-0.9.0`. Кэш `target\` не переносится (не входит в git и сборку, можно удалить вручную).
