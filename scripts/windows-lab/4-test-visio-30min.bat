@echo off
cd /d "%~dp0"
echo === Test 4 : vraie visio Teams / Meet / Zoom (30 minutes) ===
echo Mettez le son sur les haut-parleurs (pas de casque), puis rejoignez la visio.
echo Appuyez sur Entree pour arreter plus tot.
pause
record_meeting.exe --minutes 30 --out enregistrements
echo.
echo Envoyez le fichier manifest.json du dossier "enregistrements".
pause
