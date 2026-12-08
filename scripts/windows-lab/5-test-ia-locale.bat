@echo off
cd /d "%~dp0"
rem Test optionnel : necessite llama.cpp et un modele GGUF (voir LISEZMOI.txt).
rem Modifiez les deux lignes ci-dessous avec vos chemins.
set SERVER=C:\llama\llama-server.exe
set MODEL=C:\models\Qwen3.5-4B-Q4_K_M.gguf
echo === Test 5 : IA locale (nettoyage + resume) ===
llm_lab.exe --server "%SERVER%" --model "%MODEL%" --placement gpu
pause
