@echo off
cd /d "%~dp0"
echo === Test 6 : YouTube et fichiers video ===
echo Etape 1 : telechargement des outils yt-dlp, ffmpeg et Deno (une seule fois, environ 150 Mo).
media_lab.exe --setup
if errorlevel 1 goto end
echo.
set /p URL=Collez l'adresse d'une video YouTube (clic droit pour coller), puis Entree : 
if "%URL%"=="" goto end
media_lab.exe --url "%URL%" --subs
echo.
echo Le rapport est dans media-lab\rapport-media.json et le son dans media-lab.
:end
pause
