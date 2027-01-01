; The app registers its browser helper when it starts, and can open with Windows, so the
; uninstaller has to undo that.
; An update also runs the uninstaller, and then the registration should stay.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Downriver"
    DeleteRegKey HKCU "Software\Google\Chrome\NativeMessagingHosts\io.github.downriver"
    DeleteRegKey HKCU "Software\Microsoft\Edge\NativeMessagingHosts\io.github.downriver"
  ${EndIf}
!macroend
