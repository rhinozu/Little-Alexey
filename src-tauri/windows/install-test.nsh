; Little Alexey TEST installer hooks (separate data folder: com.rhinozu.littlealexey.test).
; Based on install.nsh. WebView2 is checked and, if needed, installed by Tauri's
; standard NSIS template with Microsoft's bootstrapper (webviewInstallMode in tauri.conf.json).
; Since 0.6.0 the download tools are not part of the installer: the app installs them on first
; start in the "Подготовка компонентов" window, with progress, retry and checksum verification.

!macro LITTLE_ALEXEY_INSTALLER_LOG TEXT
  CreateDirectory "$LOCALAPPDATA\com.rhinozu.littlealexey.test\logs"
  ClearErrors
  FileOpen $0 "$LOCALAPPDATA\com.rhinozu.littlealexey.test\logs\installer.log" a
  ${IfNot} ${Errors}
    FileSeek $0 0 END
    FileWrite $0 "${TEXT}$\r$\n"
    FileClose $0
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro LITTLE_ALEXEY_INSTALLER_LOG "Little Alexey TEST ${VERSION}: installation started."
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; New icon: ask Explorer to refresh shortcut and taskbar icons (SHCNE_ASSOCCHANGED, SHCNF_FLUSH).
  ; This only notifies the shell; the icon cache itself is not deleted.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0x1000, p 0, p 0)'
  DetailPrint "Компоненты для загрузки видео будут подготовлены при первом запуске."
  !insertmacro LITTLE_ALEXEY_INSTALLER_LOG "Little Alexey TEST ${VERSION}: files installed."
!macroend
