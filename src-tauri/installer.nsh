; Other PCs can only connect if Windows Firewall lets this one program in.
; Company Wi-Fi is often marked "Public" in Windows, so all profiles are covered.
!macro NSIS_HOOK_POSTINSTALL
  nsExec::Exec 'netsh advfirewall firewall delete rule name="MLV Share"'
  nsExec::Exec 'netsh advfirewall firewall add rule name="MLV Share" dir=in action=allow protocol=UDP program="$INSTDIR\MLV Share.exe" profile=any'
!macroend
!macro NSIS_HOOK_POSTUNINSTALL
  nsExec::Exec 'netsh advfirewall firewall delete rule name="MLV Share"'
!macroend
