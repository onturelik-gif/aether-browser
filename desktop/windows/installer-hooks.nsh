; The installed image often still owns its file in the handoff from Tauri.
; Probe the exact path with Restart Manager; never terminate any process.
; Result: 0 released/absent, 1 still busy at deadline, 2 could not verify.
!macro AetherWaitForImage IMAGE RESULT ATTEMPTS INTERVAL
  Push $0
  Push $1
  Push $2
  Push $3
  Push $4
  Push $R0
  StrCpy ${RESULT} 2
  System::Call 'kernel32::GetFileAttributesW(w "${IMAGE}")i.r0 ?e'
  Pop $1
  ${If} $0 = -1
    ${If} $1 = 2 ; ERROR_FILE_NOT_FOUND
    ${OrIf} $1 = 3 ; ERROR_PATH_NOT_FOUND
      StrCpy ${RESULT} 0
    ${EndIf}
  ${Else}
    IntOp $1 $0 & 0x10 ; FILE_ATTRIBUTE_DIRECTORY
    ${If} $1 = 0
      StrCpy $4 ${ATTEMPTS}
      ${DoWhile} $4 > 0
        ; A previously busy Restart Manager session can keep returning the
        ; departed owner. Only a fresh exact-file snapshot can notice the exit.
        !insertmacro RestartManager_StartSession $R0
        ${If} $R0 == ""
          StrCpy ${RESULT} 2
          ${ExitDo}
        ${EndIf}
        !insertmacro RestartManager_RegisterFile $R0 "${IMAGE}"
        ${If} $0 != 0
          !insertmacro RestartManager_EndSession $R0
          StrCpy ${RESULT} 2
          ${ExitDo}
        ${EndIf}
        ; An empty array and zero input count return MORE_DATA when busy.
        System::Call 'RSTRTMGR::RmGetList(i $R0, *i 0.r1, *i 0.r2, p 0, *i 0.r3)i.r0'
        Push $0
        !insertmacro RestartManager_EndSession $R0
        Pop $0
        ${If} $0 = 0
          ${If} $1 = 0
          ${AndIf} $2 = 0
            ${If} $3 = 0
              StrCpy ${RESULT} 0
            ${Else}
              StrCpy ${RESULT} 2
            ${EndIf}
            ${ExitDo}
          ${EndIf}
        ${ElseIf} $0 != ${ERROR_MORE_DATA}
          StrCpy ${RESULT} 2
          ${ExitDo}
        ${EndIf}
        StrCpy ${RESULT} 1
        IntOp $4 $4 - 1
        ${If} $4 > 0
          Sleep ${INTERVAL}
        ${EndIf}
      ${Loop}
    ${EndIf}
  ${EndIf}
  Pop $R0
  Pop $4
  Pop $3
  Pop $2
  Pop $1
  Pop $0
!macroend

; Tauri sends /UPDATE for an in-app relaunch; the installer waits for
; that authorized shutdown. A manual installer/uninstaller does one check.
!macro AetherCheckImageForMode IMAGE RESULT MODE ATTEMPTS INTERVAL
  ${If} ${MODE} = 1
    !insertmacro AetherWaitForImage "${IMAGE}" ${RESULT} ${ATTEMPTS} ${INTERVAL}
  ${Else}
    !insertmacro AetherWaitForImage "${IMAGE}" ${RESULT} 1 ${INTERVAL}
  ${EndIf}
!macroend

; The vendor's macro is included before this hook by Tauri's NSIS template.
; Replace its forced-close branch for our install and uninstall sections.
!ifmacrodef CheckIfAppIsRunning
  !macroundef CheckIfAppIsRunning
!endif
!macro CheckIfAppIsRunning executablePath productName
  Push $R1
  ; The updater sleeps at most 15 seconds per file, plus OS query time.
  !insertmacro AetherCheckImageForMode "${executablePath}" $R1 $UpdateMode 31 500
  ${If} $R1 = 1
    SetErrorLevel 2
    nsis_tauri_utils::StrReplace "$(appRunning)" "{{product_name}}" "${productName}"
    Pop $R1
    Abort "$R1"
  ${ElseIf} $R1 != 0
    SetErrorLevel 2
    ${If} $LANGUAGE = 1055
      Abort "Aether, önceki uygulama dosyasının kapandığını doğrulayamadı. Güncellemeyi yeniden deneyin."
    ${Else}
      Abort "Aether could not verify that the previous application file was released. Try the update again."
    ${EndIf}
  ${EndIf}
  Pop $R1
!macroend

!macro NSIS_HOOK_PREINSTALL
  !if "${PRODUCTNAME}" == "Aether"
    Push $R1
    ; The old installed Aether image has a different name. Only use the
    ; registered predecessor in this directory, never an independent install.
    ReadRegStr $R1 SHCTX "${UNINSTKEY}" "MainBinaryName"
    ${If} $R1 == "zephium-desktop.exe"
      !insertmacro CheckIfAppIsRunning "$INSTDIR\zephium-desktop.exe" "${PRODUCTNAME}"
    ${EndIf}
    Pop $R1
  !endif
!macroend

; Keep Windows' chosen ProgID unchanged. Only retarget values written by the
; previous install in this same Aether directory, not custom or other handlers.
!macro AetherRetargetExistingValue ROOT KEY NAME OLD NEW
  ReadRegStr $R0 ${ROOT} "${KEY}" "${NAME}"
  ${If} $R0 == '${OLD}'
    WriteRegStr ${ROOT} "${KEY}" "${NAME}" '${NEW}'
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !if "${PRODUCTNAME}" == "Aether"
  ${If} $OldMainBinaryName == "zephium-desktop.exe"
    Push $R0
    Push $R1
    Push $R2
    ; The legacy value name is shared with StartupApproved; keep its exact choice.
    !insertmacro AetherRetargetExistingValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Zephium" '$\"$INSTDIR\zephium-desktop.exe$\"' '$\"$INSTDIR\${MAINBINARYNAME}.exe$\"'
    ReadRegStr $R1 HKCU "Software\Clients\StartMenuInternet\Aether\Capabilities\URLAssociations" "https"
    ReadRegStr $R2 HKCU "Software\Classes\AetherURL" ""
    ${If} $R1 == "AetherURL"
    ${AndIf} $R2 == "Aether Web Page"
      !insertmacro AetherRetargetExistingValue HKCU "Software\Classes\AetherURL\shell\open\command" "" '$\"$INSTDIR\zephium-desktop.exe$\" $\"%1$\"' '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\"'
      !insertmacro AetherRetargetExistingValue HKCU "Software\Classes\AetherURL\DefaultIcon" "" '$\"$INSTDIR\zephium-desktop.exe$\",0' '$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0'
      !insertmacro AetherRetargetExistingValue HKCU "Software\Clients\StartMenuInternet\Aether\shell\open\command" "" '$\"$INSTDIR\zephium-desktop.exe$\"' '$\"$INSTDIR\${MAINBINARYNAME}.exe$\"'
      !insertmacro AetherRetargetExistingValue HKCU "Software\Clients\StartMenuInternet\Aether\DefaultIcon" "" '$\"$INSTDIR\zephium-desktop.exe$\",0' '$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0'
    ${EndIf}
    Pop $R2
    Pop $R1
    Pop $R0
  ${EndIf}
  !endif
!macroend

; Zephium registers itself as a browser per user when asked to become the
; default (desktop/src/default_browser/windows.rs), under names taken from its
; product name so Stable, Nightly and Dev each have their own. Uninstalling
; removes only this product's registration so Default apps never lists a
; browser that is gone.
!macro NSIS_HOOK_POSTUNINSTALL
  Push $R0
  Push $R1
  ${If} $UpdateMode <> 1
    !if "${PRODUCTNAME}" == "Aether"
    ReadRegStr $R0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Zephium"
    ${If} $R0 == '$\"$INSTDIR\${MAINBINARYNAME}.exe$\"'
      DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Zephium"
    ${EndIf}
    !endif
    ; The URL class is the one this product's capabilities name, and only while
    ; it is still the class Zephium wrote for it.
    ReadRegStr $R0 HKCU "Software\Clients\StartMenuInternet\${PRODUCTNAME}\Capabilities\URLAssociations" "https"
    ${If} $R0 != ""
      ReadRegStr $R1 HKCU "Software\Classes\$R0" ""
      ${If} $R1 == "${PRODUCTNAME} Web Page"
        DeleteRegKey HKCU "Software\Classes\$R0"
      ${EndIf}
    ${EndIf}
    DeleteRegKey HKCU "Software\Clients\StartMenuInternet\${PRODUCTNAME}"
    DeleteRegValue HKCU "Software\RegisteredApplications" "${PRODUCTNAME}"
  ${EndIf}
  Pop $R1
  Pop $R0
!macroend
