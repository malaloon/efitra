; Efitra's additions to Tauri's Windows installer.
;
; Uninstall, with "Also delete my chats, journal and models" ticked (and not
; during an update): Tauri removes %APPDATA%\app.efitra and
; %LOCALAPPDATA%\app.efitra (the web view's files). Efitra's own data is in
; %APPDATA%\efitra (database, efitra.key, models, logs) and its API keys in
; the Windows credential store ("<name>.app.efitra"): removed here too. The
; key file and the database go together, so no encrypted data is left
; without its key or the other way round.
;
; Data folder: on a fresh install (no update, no Efitra data yet), the data
; goes in $INSTDIR\data, so the disk picked for Efitra also holds its
; models: written to %APPDATA%\efitra\location.txt (UTF-16LE, no BOM, see
; engine/location.rs). Data moved elsewhere (first-run screen or Settings >
; Your data > Move) is in that same file. With the box ticked, that folder is
; removed only when its name is one of Efitra's (data, Efitra data, Efitra),
; so nothing else on that drive is ever touched. Unticked, it stays (Tauri
; only removes $INSTDIR if it is empty).
;
; Install: the two models every user needs are downloaded from Hugging Face
; by efitra.exe itself (see src/engine/install_helper.rs): document search
; (Qwen3 Embedding, 610 MB) into $INSTDIR\search and Private mode's privacy
; checker (PII-Tracer, 659 MB) into $INSTDIR\pii-tracer. It moves this
; page's progress bar and status line and prints its lines in the details
; box. Files already there and unchanged are kept, so updates download
; nothing. If it fails: Retry carries on; Cancel removes what was installed
; (an update is left in place instead, the app fetches them at its next
; launch).

!macro NSIS_HOOK_POSTINSTALL
  GetDlgItem $R0 $HWNDPARENT 1038
  SendMessage $R0 ${WM_SETTEXT} 0 "STR:Downloading document search and Private mode's privacy checker."
  FindWindow $R1 "#32770" "" $HWNDPARENT
  GetDlgItem $R2 $R1 1004
  GetDlgItem $R3 $R1 1006
  efitra_models_try:
    nsExec::ExecToLog '"$INSTDIR\${MAINBINARYNAME}.exe" --install-models "$INSTDIR" $R2 $R3'
    Pop $0
    ${If} $0 != 0
      MessageBox MB_ICONEXCLAMATION|MB_RETRYCANCEL "$(modelsFailed)" /SD IDCANCEL IDRETRY efitra_models_try
      ${If} $UpdateMode = 1
        DetailPrint "$(modelsLater)"
      ${Else}
        DetailPrint "$(removingEfitra)"
        ExecWait '"$INSTDIR\uninstall.exe" /S _?=$INSTDIR'
        Delete "$INSTDIR\uninstall.exe"
        RMDir "$INSTDIR"
        Abort "$(notInstalledModels)"
      ${EndIf}
    ${EndIf}
  SendMessage $R0 ${WM_SETTEXT} 0 "STR:Please wait while ${PRODUCTNAME} is being installed."

  ; Fresh install: keep the data next to the app. Not when Efitra already
  ; has data (a reinstall after an uninstall that kept it): that stays.
  ; Not either when a `data` folder is already there (installed into a
  ; folder of the user's, like D:\): it isn't Efitra's, so the data stays
  ; in the default place. The marker file is what lets the uninstaller
  ; remove the folder later.
  ${If} $UpdateMode <> 1
  ${AndIfNot} ${FileExists} "$APPDATA\efitra\location.txt"
  ${AndIfNot} ${FileExists} "$APPDATA\efitra\efitra.db"
  ${AndIfNot} ${FileExists} "$INSTDIR\data\*.*"
    CreateDirectory "$INSTDIR\data"
    ClearErrors
    FileOpen $1 "$INSTDIR\data\efitra-data.txt" w
    ${IfNot} ${Errors}
      FileWrite $1 "This folder holds Efitra's data. Efitra and its uninstaller only remove a data folder with this file in it.$\r$\n"
      FileClose $1
    ${EndIf}
    CreateDirectory "$APPDATA\efitra"
    ClearErrors
    FileOpen $1 "$APPDATA\efitra\location.txt" w
    ${IfNot} ${Errors}
      FileWriteUTF16LE $1 "$INSTDIR\data"
      FileClose $1
      DetailPrint "$(dataFolderAt) $INSTDIR\data"
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; The downloaded models aren't in Tauri's file list: removed here (kept
  ; during an update).
  ${If} $UpdateMode <> 1
    RmDir /r "$INSTDIR\pii-tracer"
    RmDir /r "$INSTDIR\search"
    RMDir "$INSTDIR"
  ${EndIf}
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    ClearErrors
    FileOpen $1 "$APPDATA\efitra\location.txt" r
    ${IfNot} ${Errors}
      FileReadUTF16LE $1 $2
      FileClose $1
      StrCpy $3 $2 "" -7
      StrCpy $4 $2 "" -12
      StrCpy $5 $2 "" -5
      ; Only a folder Efitra made: one of its names, with its marker file
      ; (see engine/location.rs).
      ${If} ${FileExists} "$2\efitra-data.txt"
        ${If} $3 == "\Efitra"
        ${OrIf} $4 == "\Efitra data"
        ${OrIf} $5 == "\data"
          RmDir /r "$2"
        ${EndIf}
      ${EndIf}
    ${EndIf}
    RmDir /r "$APPDATA\efitra"
    ; Now that its data folder may be gone, the install folder too, if empty.
    RMDir "$INSTDIR"
    nsExec::Exec `powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "cmdkey /list | ForEach-Object { if ($$_ -match '^\s*Target:\s*(.+\.app\.efitra)\s*$$') { cmdkey /delete:$$($$Matches[1]) | Out-Null } }"`
    Pop $0
  ${EndIf}
!macroend
