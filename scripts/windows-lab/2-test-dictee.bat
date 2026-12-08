@echo off
cd /d "%~dp0"
echo === Test 2 : insertion de texte (dictee) ===
echo 1. Copiez un mot quelconque (Ctrl+C) AVANT de continuer.
echo 2. Ouvrez le Bloc-notes, Word ou Teams a cote.
echo 3. Appuyez sur une touche, puis cliquez dans le champ de texte dans les 5 secondes.
pause
inject_test.exe
echo.
echo Verifiez : la phrase est apparue avec ses accents, puis a ete effacee,
echo et Ctrl+V colle toujours votre mot copie.
pause
