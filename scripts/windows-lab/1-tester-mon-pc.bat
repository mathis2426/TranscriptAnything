@echo off
cd /d "%~dp0"
echo === Test 1 : detection du materiel (carte graphique, memoire) ===
echo.
hwinfo.exe
hwinfo.exe --json > rapport-materiel.json
echo.
echo Rapport enregistre dans rapport-materiel.json (a envoyer dans la conversation).
pause
