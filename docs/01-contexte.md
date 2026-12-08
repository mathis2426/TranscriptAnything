# 01 — Contexte du projet Transcript Anything

> Source : page Notion « Transcript Anything » (espace *Projets*), lue le 2026-12-08.

## 1. Vision

**Transcript Anything** est une application de **transcription audio (speech-to-text) propulsée par une IA 100 % locale**.
Aucune donnée audio, texte ou métadonnée ne quitte la machine de l'utilisateur pour le traitement IA.
La confidentialité est le principe fondateur, pas une option.

> *« Application de transcription audio à l'aide d'IA locale pour garder toutes les data privées. »*

## 2. Cas d'usage (issus du cahier des charges)

| # | Mode | Besoin exprimé | Traduction fonctionnelle |
|---|------|----------------|--------------------------|
| 1 | **Réunion** | « transcrire les réunions en identifiant les différentes parties de cette dernière avec résumé de réunion » | Capture micro + audio système (visio sans bot), transcription horodatée, **diarisation** (qui parle), **découpage en parties/sujets** (chapitres), **résumé** structuré (décisions, actions, questions ouvertes). |
| 2 | **Dictée** | « Dictée améliorée avec correction d'erreur intelligente » | Raccourci global → parler → texte inséré dans l'application active. Post-traitement LLM local : ponctuation, grammaire, suppression des hésitations, respect du vocabulaire personnel, modes (brut / propre / reformulé). |
| 3 | **Vidéo / YouTube** | « transcription de vidéo YouTube ou fichier vidéo pour extraire le texte et produire un résumé » | Import d'un fichier audio/vidéo ou d'une URL YouTube → extraction audio → transcription → résumé + chapitres. Exports texte et sous-titres. |
| 4 | **Intégrations** | « connexion possible avec MCP ou API, par exemple Notion » | Serveur **MCP** local exposant les transcriptions (recherche, lecture, résumé) + **API locale** ; export vers Notion **à l'initiative explicite** de l'utilisateur. |
| 5 | **Bilingue FR/EN mélangé** *(ajout 2026-12-08)* | « pouvoir mixer le français et l'anglais » | Reconnaissance correcte quand le locuteur alterne entre français et anglais, **y compris au sein d'une même phrase** (*code-switching* : « on doit push la feature avant la deadline »), chaque mot étant écrit dans sa langue. Valable pour les 3 modes. |
| 6 | **Live auto-correctif** *(ajout 2026-12-08)* | « pouvoir se corriger, qui corrige le texte de transcription affiché en direct, avec plus ou moins de latence » | (a) Le texte affiché en direct est **provisoire puis révisé** par une passe plus précise. (b) Les **auto-corrections orales** sont appliquées (« lundi… non, mardi » → « mardi »), tout en conservant le verbatim en réunion. (c) **Latence réglable** par préréglages (Instantané / Équilibré / Précis). |

## 3. Principes directeurs

1. **Local-first & privacy-by-design** : inférence (STT, diarisation, LLM) exécutée sur l'appareil. Pas de télémétrie par défaut. Les seules sorties réseau sont : téléchargement des modèles, téléchargement YouTube demandé, et exports/intégrations déclenchés par l'utilisateur.
2. **Fonctionne hors ligne** une fois les modèles téléchargés.
3. **Bon en français** (langue principale de l'utilisateur) et en anglais.
4. **Adaptatif au matériel** : fonctionne sur CPU seul, accéléré sur Apple Silicon (Metal), GPU NVIDIA (CUDA) ou Vulkan.
5. **Ouvert** : formats d'export standards, MCP pour brancher n'importe quel assistant IA (Claude Desktop, etc.).

## 4. Utilisateurs cibles (hypothèses)

- **Professionnels en réunion** (consultants, managers, chercheurs) soumis à des contraintes de confidentialité (RGPD, secret professionnel, santé, juridique).
- **Rédacteurs / développeurs** qui dictent plus vite qu'ils ne tapent.
- **Apprenants / veilleurs** qui consomment beaucoup de vidéo et veulent texte + résumé.
- **Utilisateurs d'outils de notes** (Notion, Obsidian) voulant centraliser les comptes rendus.

## 5. Périmètre

### Dans le périmètre (V1)
- Application desktop (macOS, Windows, Linux).
- Les 3 modes + bibliothèque de transcriptions consultable + recherche.
- Exports : Markdown, TXT, SRT/VTT, JSON, DOCX.
- Serveur MCP local + export Notion.

### Hors périmètre V1 (pistes ultérieures)
- Applications mobiles.
- Synchronisation multi-appareils (éventuellement chiffrée de bout en bout plus tard).
- Traduction simultanée.
- Mode « cloud optionnel » (non prioritaire, contraire au positionnement).

## 6. Contraintes & exigences non fonctionnelles

| Domaine | Exigence cible |
|---------|----------------|
| Confidentialité | 0 appel réseau pendant la transcription ; audit possible (mode « avion » testable). |
| Latence dictée | < 1 s entre fin de parole et insertion du texte (machine récente). |
| Débit batch | ≥ 10× temps réel sur Apple Silicon / GPU ; ≥ 1× sur CPU récent avec modèle léger. |
| Qualité FR | WER cible < 10 % sur parole claire. |
| Code-switching FR/EN | WER cible < 12 % sur le corpus mixte ; aucun mot anglais « francisé » ni traduit. |
| Live | Texte provisoire visible en < 500 ms (préréglage Instantané) ; texte stabilisé en < 2 s (Équilibré). |
| Mémoire | Fonctionnel avec 8 Go de RAM (modèles légers), optimal à 16 Go et plus. |
| Légal | Consentement à l'enregistrement (rappel UI), respect des licences des modèles, YouTube via yt-dlp à l'initiative de l'utilisateur. |

## 7. Décisions du porteur (2026-12-08)
| Question | Décision |
|---|---|
| Plateforme prioritaire | **Windows**, puis macOS et Linux |
| Distribution | **Open source, licence MIT** |
| Matériel de référence | **PC avec GPU de 8 Go et de 6 Go de VRAM** ; modèles plus légers proposés au choix ; calibrage + débordement RAM/SSD (cf. [doc 07](07-materiel-memoire.md)) |
| Enrôlement de voix | V2 (proposition par défaut, non contestée) |

## 7 bis. Questions ouvertes initiales (historique)

1. Plateforme prioritaire pour le MVP : macOS (Apple Silicon) ou Windows ?
2. Modèle de distribution : open-source (licence ?), freemium ou payant ?
3. Profil matériel minimal à garantir (8 Go RAM sans GPU ?).
4. Faut-il l'enrôlement de voix (reconnaître « Marie » d'une réunion à l'autre) dès la V1 ?
5. Intégrations prioritaires au-delà de Notion (Obsidian, Google Docs, Slack…) ?
