> **Отложено (17.12.2026).** Автообновление приложения не настроено; материалы хранятся в `old\msvc-app-updates-0.9.0\`. Чтобы продолжить: `scripts\cleanup-0.9.0.ps1 -Restore -Category msvc-app-updates-0.9.0`, затем шаги ниже.

# Выпуск обновлений Little Alexey

Всё собирает один сценарий; публикация — отдельное действие, только с вашего решения.

## Один раз
1. Подготовить среду (проверяет и подсказывает; ставит только с ключом `-InstallMissing`):
   `powershell -ExecutionPolicy Bypass -File scripts\build-msvc.ps1 -CheckOnly`
2. Создать ключ обновлений (если ключ уже есть, сценарий ничего не делает):
   `powershell -ExecutionPolicy Bypass -File scripts\build-msvc.ps1 -NewKey`
   Tauri дважды попросит пароль. Ключ — `%USERPROFILE%\.little-alexey\updater\` (доступ только у вашей учётной записи). Скопируйте эту папку на флешку и сохраните пароль в менеджере паролей. Ключ и пароль никому не передавайте и не присылайте в чат.
3. Создать на GitHub **публичный** репозиторий `rhinozu/little-alexey-releases` (Create repository → Public, без README). В нём будут только файлы выпусков; исходники остаются в закрытом `Little-Alexey`.

## Каждый выпуск
1. Поднять версию в `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `src-tauri/engine/Cargo.toml`, выполнить `cargo update -p little-alexey -p little-alexey-engine --offline` и написать `reports\<версия>\CHANGELOG.md` и короткий `RELEASE_NOTES.md` (его видят пользователи в окне обновления).
2. Собрать: `powershell -ExecutionPolicy Bypass -File scripts\build-msvc.ps1` (спросит пароль ключа).
   Сценарий проверит среду и версии, соберёт MSVC-установщик, подпишет пакет обновления, проверит подпись, `latest.json`, состав и контрольные суммы. Результат — `dist\Release_<версия>-msvc\`, а в `publish\` — ровно то, что выкладывается: установщик, `.sig`, `latest.json`, `RELEASE_NOTES.md`, `SHA256.txt`.
3. Опубликовать (вручную, когда решите): в `little-alexey-releases` → Releases → Draft a new release → тег `v<версия>` → описание из `RELEASE_NOTES.md` → приложить файлы из `publish\` → Publish release (отметка Latest).
4. Установленные копии с этим ключом при следующем запуске покажут «доступна версия …».

## Как это устроено
- Приложение проверяет `https://github.com/rhinozu/little-alexey-releases/releases/latest/download/latest.json` при запуске; без обновления и без сети ничего не показывает.
- Пакет принимается только с подписью ключа, открытая часть которого встроена в приложение; повреждённый, неподписанный, чужой, старый или не для Windows x64 — отклоняется.
- Установка — только после «Установить» и только без идущих загрузок и без «Проверить приложение». Настройки и компоненты в `%LOCALAPPDATA%\com.rhinozu.littlealexey` не затрагиваются.
- Первая сборка с ключом должна попасть к пользователям вручную (установка поверх): копии без ключа обновиться сами не могут.
- Authenticode не используется, поэтому SmartScreen при ручной установке может предупреждать.

## Проверка без публикации
`powershell -ExecutionPolicy Bypass -File scripts\test-update-local.ps1` — полный цикл на отдельной TEST-установке (свой идентификатор и папки) с временным ключом и локальным сервером: TEST 0.9.0 находит TEST 0.9.1, скачивает, проверяет подпись, по «Установить» обновляется; сценарий проверяет версию и сохранность данных, удаляет TEST-установку и пишет `reports\0.9.0\Windows_Update_Test.txt`. Рабочая Little Alexey не затрагивается.
