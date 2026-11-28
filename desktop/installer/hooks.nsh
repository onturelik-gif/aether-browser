; Pre-install hook for Aether Windows NSIS installer.
; Ensures any lingering Aether / WebView2 processes are terminated and their
; file handles released before NSIS extracts the updated executable.
!macro NSIS_HOOK_PREINSTALL
  Push $0
  Push $1
  ; Give the exiting app a short grace period to finish closing cleanly.
  Sleep 700
  ; Terminate any lingering Aether or legacy zephium-desktop processes and child trees.
  nsExec::ExecToStack 'taskkill /F /IM Aether.exe /T'
  Pop $0
  Pop $1
  nsExec::ExecToStack 'taskkill /F /IM zephium-desktop.exe /T'
  Pop $0
  Pop $1
  ; Wait briefly so Windows releases executable and DLL file handles.
  Sleep 400
  Pop $1
  Pop $0
!macroend

; Preserve per-user default browser registration cleanup on uninstall.
!macro NSIS_HOOK_POSTUNINSTALL
  Push $R0
  Push $R1
  ReadRegStr $R0 HKCU "Software\Clients\StartMenuInternet\${PRODUCTNAME}\Capabilities\URLAssociations" "https"
  ${If} $R0 != ""
    ReadRegStr $R1 HKCU "Software\Classes\$R0" ""
    ${If} $R1 == "${PRODUCTNAME} Web Page"
      DeleteRegKey HKCU "Software\Classes\$R0"
    ${EndIf}
  ${EndIf}
  DeleteRegKey HKCU "Software\Clients\StartMenuInternet\${PRODUCTNAME}"
  DeleteRegValue HKCU "Software\RegisteredApplications" "${PRODUCTNAME}"
  Pop $R1
  Pop $R0
!macroend
