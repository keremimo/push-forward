; Ask an open app to end, before its file is replaced or deleted. See CLOSE in src/main.rs
!macro CLOSE_APP
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --close'
    Sleep 1500
  ${EndIf}
!macroend
!macro NSIS_HOOK_PREINSTALL
  !insertmacro CLOSE_APP
!macroend
!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro CLOSE_APP
!macroend
