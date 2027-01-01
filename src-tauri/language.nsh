!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Lamma" "Language" "$LANGUAGE"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegValue HKCU "Software\Lamma" "Language"
  DeleteRegKey /ifempty HKCU "Software\Lamma"
!macroend
