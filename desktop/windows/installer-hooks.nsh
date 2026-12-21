; Upgrade only this product's previous image, never an unrelated Zephium install.
; Restart Manager uses the exact installed file. Do not force-close any process.
!macro NSIS_HOOK_PREINSTALL
  !if "${PRODUCTNAME}" == "Aether"
  Push $0
  Push $1
  Push $2
  Push $3
  Push $R0
  Push $R1
  ReadRegStr $R1 SHCTX "${UNINSTKEY}" "MainBinaryName"
  ${If} $R1 == "zephium-desktop.exe"
  ${AndIf} ${FileExists} "$INSTDIR\zephium-desktop.exe"
    StrCpy $R1 1 ; fail closed if Restart Manager cannot inspect this file
    !insertmacro RestartManager_StartSession $R0
    ${If} $R0 != ""
      !insertmacro RestartManager_RegisterFile $R0 "$INSTDIR\zephium-desktop.exe"
      ${If} $0 = 0
        System::Call 'RSTRTMGR::RmGetList(p R0, *i .r1, *i .r2, p 0, *i .r3) i .r0'
        ${If} $0 = 0
          StrCpy $R1 0
        ${EndIf}
      ${EndIf}
      !insertmacro RestartManager_EndSession $R0
    ${EndIf}
    ${If} $R1 != 0
      SetErrorLevel 2
      nsis_tauri_utils::StrReplace "$(appRunning)" "{{product_name}}" "${PRODUCTNAME}"
      Pop $R1
      Abort "$R1"
    ${EndIf}
  ${EndIf}
  Pop $R1
  Pop $R0
  Pop $3
  Pop $2
  Pop $1
  Pop $0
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
