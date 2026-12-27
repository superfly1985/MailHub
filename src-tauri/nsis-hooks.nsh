; MailHub 卸载钩子：卸载文件之前先收尾。
; 背景：邮件库等用户数据放在安装目录（或用户外置的目录），卸载器只能删空目录，
; 以前会留下"看起来像残留"的数据目录，被当成垃圾误删过邮件库；
; 凭据管理器里的授权码和注册表 HKCU\Software\mailhub 也从来没人清，残留成孤立敏感数据。
; 收尾动作在 bin\mailhub-onboard.exe 的 uninstall-cleanup 子命令里：
;   默认清凭据 + 注册表，用户数据保留并写 %TEMP%\MailHub-uninstall-info.txt 说明位置；
;   勾选"删除应用数据"（或静默 /DELETEAPPDATA）时连用户数据一起删。
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
    ExecWait `"$INSTDIR\bin\mailhub-onboard.exe" uninstall-cleanup --yes --purge-data`
    DetailPrint "已删除用户数据、系统凭据与注册表项"
  ${Else}
    ExecWait `"$INSTDIR\bin\mailhub-onboard.exe" uninstall-cleanup --yes`
    DetailPrint "已清理系统凭据与注册表项；用户数据已保留，位置见 $TEMP\MailHub-uninstall-info.txt"
  ${EndIf}
!macroend

; 安装完成后把卸载登记项写规范：模板给 InstallLocation 带引号（用户照着找自定义目录会踩坑），
; DisplayVersion 在老版本覆盖安装/升级链路上可能残留旧值
!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr SHCTX "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
!macroend
