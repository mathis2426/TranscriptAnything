@echo off
cd /d "%~dp0"
echo === Test 3 : enregistrement micro + son du PC (2 minutes) ===
echo Lancez une video YouTube avec le son, et parlez de temps en temps.
echo.
record_meeting.exe --list
pause
record_meeting.exe --seconds 120 --out enregistrements
echo.
echo Les fichiers sont dans le dossier "enregistrements".
pause
