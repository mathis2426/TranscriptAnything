# Guide : tester Transcript Anything sur votre PC Windows

> Pour le porteur de projet. Aucune connaissance technique n'est nécessaire.

## 1. Télécharger la dernière version de test
1. Ouvrez https://github.com/mathis2426/TranscriptAnything/actions (connecté à votre compte GitHub).
2. Cliquez sur l'exécution **CI** la plus récente qui porte une **coche verte** ✅.
3. Descendez jusqu'à la section **Artifacts**, puis cliquez sur **transcript-anything-windows-x64-setup**. Un fichier `.zip` se télécharge.
4. Décompressez le `.zip` (clic droit → *Extraire tout*). Vous obtenez un fichier `Transcript Anything_…_x64-setup.exe`.

## 2. Installer
1. Double-cliquez sur le fichier `…-setup.exe`.
2. Windows affiche **« Windows a protégé votre ordinateur »**. C'est normal : la version de test n'est pas encore signée (la signature est prévue en phase 6). Cliquez sur **Informations complémentaires**, puis sur **Exécuter quand même**.
3. Suivez l'installation, puis lancez **Transcript Anything** depuis le menu Démarrer.

## 3. Le kit de test (essais techniques de la phase 1)
Dans la même page **Artifacts**, téléchargez aussi **transcript-anything-windows-kit-de-test**. Décompressez-le, puis ouvrez **LISEZMOI.txt** et double-cliquez sur les fichiers `.bat` dans l'ordre :

| Fichier | Durée | Ce qu'il vérifie | Ce qu'il faut me renvoyer |
|---|---|---|---|
| `1-tester-mon-pc.bat` (remplacé par **Réglages → Gérer les modèles → Tester mon PC** dans l'application) | 10 s | Carte graphique, mémoire, réglages proposés | Le fichier `rapport-materiel.json` |
| `2-test-dictee.bat` | 1 min | L'application sait écrire puis effacer dans Bloc-notes, Word, Teams… | Pour chaque application : OK / partiel / rien |
| `3-test-enregistrement-2min.bat` | 2 min | Enregistrement simultané du micro et du son du PC | « Les deux fichiers s'écoutent bien » ou non |
| `4-test-visio-30min.bat` | 30 min | Le vrai cas : une visio Teams/Meet/Zoom | Le fichier `manifest.json` |
| `5-test-ia-locale.bat` | 10 min | L'IA locale (optionnel, plus technique) | Le texte affiché à la fin |
| `6-test-youtube.bat` | 3 min | Téléchargement des outils vidéo, puis du son d'une vidéo YouTube (collez son adresse quand on vous la demande) | Le fichier `media-lab\rapport-media.json` |

## 4. Ce que vous pouvez tester dans l'application
L'application s'ouvre sur l'**Accueil** : « Que voulez-vous transcrire ? » et trois grands choix (**Une réunion**, **Une dictée**, **Un fichier ou une vidéo**). Le menu de gauche n'a plus que trois entrées : **Accueil**, **Bibliothèque** et **Réglages**. L'écran **Modèles** se trouve désormais dans **Réglages → Gérer les modèles**. Chaque écran ouvert depuis l'Accueil a un lien **‹ Accueil** en haut pour revenir.

| Écran | À faire | Ce qui doit se passer |
|---|---|---|
| **Accueil → Une dictée** → *Démo simulée* → *Simuler* | Regarder la démo, essayer le curseur de latence | Le texte apparaît en gris, se corrige, puis se nettoie (« lundi, non pardon, mardi » → « mardi ») |
| **Réglages → Gérer les modèles** → *Tester mon PC* | Choisir la langue parlée, cliquer « Tester mon PC » | Votre matériel en mots simples, puis 1 à 3 choix (Léger / Équilibré / Qualité). Un choix grisé explique pourquoi il n'est pas disponible. |
| **Réglages → Gérer les modèles** → *Choisir cette configuration* puis *Télécharger* | Accepter la licence, lancer un téléchargement, essayer *Annuler* puis *Reprendre* | La barre avance, la reprise repart là où elle s'était arrêtée, l'état passe à « Prêt » |
| **Réglages** | Changer de thème | Clair / sombre |
| **Accueil → Une réunion** | Enregistrer une visio (voir § 4.8) | Deux barres de niveau pendant l'enregistrement, puis la transcription « Moi » / « Participants » et le compte rendu |

| Accueil | Dictée (démo) | Modèles |
|---|---|---|
| ![Accueil](img/ui-v2-accueil-clair-1280.png) | ![Dictée, démo simulée](img/ui-v2-dictee-demo-clair-1280.png) | ![Modèles](img/ui-v2-modeles-clair-1280.png) |

Les vrais moteurs (transcription, IA) arriveront au fil de la phase 1. Ce guide sera complété à chaque nouvel essai : capture du son d'une visio, raccourci de dictée, calibrage « Tester mon PC ».

### 4.1 La vraie dictée (nouveau)
Il faut un micro (écouteurs avec micro, casque ou webcam).

1. **Réglages → Gérer les modèles** → choisissez la langue **Français** → *Tester mon PC* → *Choisir cette configuration*.
2. Téléchargez les 3 modèles demandés : **Silero VAD v6**, **Nemotron 3.5 streaming**, **Parakeet TDT v3** (environ 1,5 Go au total). L'application les décompresse toute seule. La liste de l'écran **Modèles** contient d'office tous les modèles dont la dictée a besoin, même ceux hors configuration (détection de la parole, remplaçant d'un modèle pas encore pris en charge en direct). S'il en manque un, l'écran **Dictée** l'indique « manquant » et propose le bouton **Télécharger les modèles manquants**, qui ouvre l'écran **Modèles** (le lien **‹ Réglages** en haut ramène aux réglages).
3. **Accueil → Une dictée** → mode **Micro réel** → langue parlée **Français** → activez **Dicter avec le raccourci**. Attendez « Moteurs prêts » (environ une minute la première fois).
4. Cliquez **Tester ici**, parlez quelques phrases, puis **Arrêter** : le texte apparaît en gris, se corrige, puis se nettoie. Rien n'est tapé ailleurs.
5. Ouvrez le **Bloc-notes**, cliquez dedans, **maintenez le raccourci** affiché à l'écran (Ctrl+Maj+Espace par défaut), parlez, relâchez : le texte s'écrit dans le Bloc-notes. Pendant que vous parlez, une **pastille sombre** s'affiche en bas de l'écran avec le texte entendu, un minuteur et « Relâcher pour insérer ».
6. Essayez une correction (« rendez-vous lundi non pardon mardi ») et « efface ça » au début d'une dictée (efface la dictée précédente).

À me renvoyer : ce qui marche ou non à chaque étape, et une phrase dictée telle qu'elle apparaît. Pour l'instant, le mélange français/anglais est moins bon (le petit modèle peut traduire au lieu de transcrire) : testez d'abord en français.

### 4.2 Version carte graphique (NVIDIA)
Une seconde version de l'application utilise la carte graphique NVIDIA pour la dictée en direct en **français + anglais mélangés**, avec le modèle **Kyutai**, plus précis sur ce mélange. Elle utilise aussi la carte graphique pour le **texte final** de la dictée (celui qui remplace le texte gris), avec le modèle **Whisper large-v3-turbo**, en **français** comme en **français + anglais mélangés** : nettement moins d'erreurs sur les mots anglais techniques (« merge », « pull request », « feedback »…) et avec un micro Bluetooth (AirPods), voir le tableau du doc 06 § 2.7. Elle convient aux cartes **NVIDIA GeForce RTX série 30 ou plus récentes** (par exemple la RTX 3060 de votre portable). Sur une carte plus ancienne, elle reprend d'elle-même le modèle habituel (Nemotron) et l'indique.

1. **Mettez à jour le pilote NVIDIA** : application *NVIDIA App* (ou *GeForce Experience*) → *Pilotes* → *Rechercher les mises à jour*. Il faut un pilote récent (version 560 ou plus).
2. Sur la page **Artifacts** (§ 1), téléchargez **transcript-anything-windows-x64-gpu-setup**. Le fichier est gros (plusieurs centaines de Mo) car il contient les bibliothèques de NVIDIA. S'il n'apparaît pas, la fabrication de cette version (encore expérimentale) a échoué : dites-le-moi.
3. Décompressez-le et lancez `Transcript Anything GPU_…_x64-setup.exe`, en passant l'avertissement de Windows comme au § 2. Elle s'installe **à côté** de la version normale, sous le nom **Transcript Anything GPU** ; la barre de titre indique « version carte graphique (NVIDIA) ». Les deux versions partagent les modèles et les réglages : n'en ouvrez qu'une à la fois.
4. **Réglages → Gérer les modèles** → langue **Français + anglais mélangés** → *Tester mon PC* → *Choisir cette configuration* (Équilibré).
5. Téléchargez les modèles demandés : **Kyutai STT 1B (en_fr)** (le plus gros, environ 2 Go, 4 fichiers ; l'écran affiche une estimation), **OpenAI Whisper large-v3-turbo** (un seul fichier d'environ 550 Mo) et **Silero VAD v6**. Nemotron et Qwen3-ASR 0.6B ne sont demandés que si la carte graphique ne peut pas servir. Si vous aviez choisi une configuration avant cette version, refaites *Tester mon PC* → *Choisir cette configuration* : Whisper n'est proposé qu'à partir de cette version. En **Français** seul, la configuration demande Whisper à la place de Parakeet.
6. **Accueil → Une dictée** → mode **Micro réel** → langue parlée **Français + anglais mélangés** → activez **Dicter avec le raccourci**. Le **premier** chargement peut prendre plusieurs minutes : la carte graphique prépare ses programmes une fois pour toutes. Les fois suivantes, c'est bien plus rapide.
7. Dans **Modèles nécessaires**, Kyutai doit apparaître avec la mention « Sur la carte graphique (NVIDIA GeForce RTX 3060 Laptop GPU · bf16) », et Whisper (rôle passe finale) avec « Sur la carte graphique (NVIDIA GeForce RTX 3060 Laptop GPU) ». Testez ensuite comme au § 4.1 (étapes 4 à 6), en mélangeant français et anglais.

**Ce qu'il faut attendre de Whisper** : le texte final arrive environ une seconde après le relâchement du raccourci (un peu plus la toute première fois). Il garde les mots anglais dans une phrase française. Si vous changez de langue **d'une phrase à l'autre** (« Je t'envoie le lien. Let me know if you can join. »), marquez une petite pause entre les deux phrases : chaque morceau est alors reconnu dans sa langue. Sans pause, la phrase dans l'autre langue peut être oubliée ou traduite : dites-moi si cela arrive souvent. Avec les AirPods, le son passe en qualité « téléphone » dès que le micro est utilisé : c'est normal, Whisper reste le plus fiable dans ce cas d'après nos mesures, mais le micro intégré du portable ou un casque filaire donnent un meilleur résultat.

**Si ça ne marche pas**, envoyez-moi :
- une capture de l'écran **Dictée** (liste **Modèles nécessaires** et message éventuel). Si Nemotron s'affiche avec « À la place de « Kyutai… » : carte graphique non utilisable : … », ou Qwen3-ASR 0.6B (ou Parakeet) avec « À la place de « OpenAI Whisper… » », la fin de la phrase donne la raison (mémoire, pilote trop ancien…) ; la dictée marche quand même, avec le modèle habituel ;
- si l'application ne s'ouvre pas du tout (message sur un fichier `.dll` manquant, par exemple `nvcuda.dll`) : une capture du message. En attendant, utilisez la version normale ;
- en option, pendant une dictée : *Gestionnaire des tâches* → *Performances* → *GPU NVIDIA* : une capture montrant l'utilisation et la « mémoire GPU dédiée ».

### 4.3 Choisir le micro (nouveau)
Les écouteurs Bluetooth (AirPods, casques sans fil) passent en mode **« mains libres »** dès que leur micro est utilisé : le son est alors transmis en basse qualité et la dictée se trompe bien plus souvent. Le micro intégré du PC portable ou un micro USB donne de meilleurs résultats, même avec les AirPods dans les oreilles pour écouter.

1. **Accueil → Une dictée** → mode **Micro réel**. Dans le panneau **Dictée réelle**, la liste **Micro** montre les micros du PC (le premier est celui choisi par Windows).
2. Choisissez le micro intégré (souvent « Réseau de microphones » ou « Microphone (Realtek…) »). Si vous choisissez un micro dont le nom contient « Mains libres », « Hands-Free », « AirPods » ou « Headset », un encadré orange rappelle que la qualité sera moindre.
3. Cliquez **Tester ici** et parlez : la barre **Niveau du micro** bouge avec votre voix. Si elle reste presque vide et que le message « Le son est très faible » s'affiche, rapprochez-vous du micro ou montez son volume (*Paramètres Windows → Système → Son → Entrée*).
4. Le choix est mémorisé. Si ce micro est débranché ou éteint plus tard, la dictée utilise celui de Windows et un message rouge le signale sous la liste. Après avoir branché un micro, cliquez sur le bouton ↻ à côté de **Micro** pour mettre la liste à jour.

### 4.4 Nettoyage par IA locale (facultatif, nouveau)
Sans IA locale, la dictée retire déjà les hésitations (« euh »), les répétitions et comprend « efface ça » : le panneau indique **« Nettoyage : règles seules »**. L'IA locale ajoute les **auto-corrections** : « rendez-vous lundi, non pardon, mardi » devient « Rendez-vous mardi ». Elle tourne sur votre PC, sans Internet.

1. **Réglages → Gérer les modèles** : la liste contient deux lignes de plus, toutes deux **facultatives** :
   - **Moteur d'IA locale (llama.cpp)** : le programme qui fait tourner l'IA, téléchargé depuis la page officielle du projet llama.cpp sur GitHub. Environ **200 Mo** pour la version carte graphique (NVIDIA), **40 Mo** pour la version normale ;
   - **Qwen3.5 2B (GGUF Q4_K_M)** : le modèle de nettoyage choisi par *Tester mon PC*, environ **1,3 Go**.
   Le plus simple : dans l'écran **Dictée**, le bouton **Télécharger les modèles manquants** ouvre cette liste.
2. Revenez dans **Dictée** : le chargement des moteurs compte une étape de plus (« … (nettoyage) »). Une fois prêts, le panneau affiche **« Nettoyage par IA locale : Qwen3.5 2B (carte graphique) »** (ou « processeur »). C'est le signe que ça marche. Dictez « rendez-vous lundi non pardon mardi » : seul « mardi » doit rester.
3. Si l'IA ne démarre pas, le panneau reste sur « règles seules » et donne la raison entre parenthèses (fichier absent, mémoire insuffisante…) : envoyez-moi une capture. La dictée continue de marcher sans elle.

**Mode de correction** : sous la liste des micros, trois boutons : **Brut** (mot pour mot, rien n'est retiré, même pas « efface ça »), **Propre** (réglage conseillé : hésitations et auto-corrections retirées) et **Reformulé** (grisé : pas encore disponible, l'IA locale ne fait que retirer des mots, elle ne réécrit jamais vos phrases). Les mêmes boutons apparaissent dans la pastille en bas de l'écran pendant une dictée : on peut cliquer dessus sans perdre l'application où le texte s'écrit.

**Annuler une dictée** : pendant que vous maintenez le raccourci, appuyez sur **Échap** : la dictée s'arrête et **rien n'est écrit**. La pastille le rappelle (« Échap annuler »). Échap n'est capturé que pendant une dictée ; le reste du temps, il garde son rôle habituel dans vos applications.

### 4.5 La bibliothèque et les exports (nouveau)
Vos dictées sont maintenant **gardées** dans la **Bibliothèque**, sur votre PC uniquement. Les fichiers et vidéos importés y arriveront aussi quand l'import sera prêt.

1. Faites une dictée comme au § 4.1 (étape 4 *Tester ici* ou étape 5 avec le raccourci), puis **Arrêter**.
2. Revenez à l'**Accueil** : sous **Récemment**, la dictée apparaît (les 3 dernières au plus), avec un titre tiré de ses premiers mots, le jour, la durée et « Dictée ».
3. Ouvrez **Bibliothèque** :
   - tapez un mot dans **Rechercher**, **sans les accents** (par exemple « reunion » ou « ete ») : les dictées qui contiennent « réunion » ou « été » sont trouvées, et le passage s'affiche avec le mot surligné ;
   - essayez les filtres **Tout / Dictées / Imports / Réunions** et le tri (plus récentes, plus anciennes, titre, plus longues).
4. Cliquez une dictée : la vue **Compte rendu** s'ouvre (titre, date, durée, origine). L'onglet **Transcription** montre le texte, phrase par phrase, avec l'heure de chaque passage. L'onglet **Résumé** indique honnêtement « Le résumé arrivera avec les modèles d'IA locale » tant que l'IA locale n'est pas branchée.
5. **Exporter** → choisissez un format (**Markdown**, **Texte brut**, **Sous-titres SRT**, **Sous-titres WebVTT**, **JSON**) : la fenêtre « Enregistrer sous » de Windows s'ouvre sur *Documents*. Enregistrez, puis ouvrez le fichier (Bloc-notes pour TXT/MD/SRT/VTT/JSON ; un fichier `.srt` peut aussi être glissé sur une vidéo dans VLC). Le format Word (DOCX) viendra plus tard.
6. Bouton **⋯** → **Renommer** : changez le titre, il se met à jour partout (Accueil, Bibliothèque, recherche).
7. Bouton **⋯** → **Supprimer** : une confirmation est demandée ; la transcription disparaît de la bibliothèque et de la recherche. La suppression efface aussi les traces dans la base (elle n'est pas seulement « masquée »).
8. **Réglages → Bibliothèque** : décochez **« Enregistrer mes dictées dans la bibliothèque »**, faites une dictée : elle ne doit **pas** apparaître. Recochez ensuite (c'est le réglage par défaut).

Où sont les données ? Dans `%APPDATA%\com.transcriptanything.app\library.sqlite3` (avec deux petits fichiers `-wal` et `-shm` à côté). Rien n'est envoyé sur Internet.

| Bibliothèque | Compte rendu | Exporter |
|---|---|---|
| ![Bibliothèque](img/ui-v2-bibliotheque-bibliotheque-clair-1280.png) | ![Compte rendu](img/ui-v2-bibliotheque-compte-rendu-clair-1280.png) | ![Menu Exporter](img/ui-v2-bibliotheque-export-clair-1280.png) |

| Recherche sans accents | Dictée (sans résumé) | Accueil « Récemment » |
|---|---|---|
| ![Recherche](img/ui-v2-bibliotheque-recherche-clair-1280.png) | ![Dictée sans résumé](img/ui-v2-bibliotheque-dictee-sans-resume-clair-1280.png) | ![Accueil](img/ui-v2-bibliotheque-accueil-clair-1280.png) |

Les captures viennent de la démo du navigateur (exemples fictifs) ; dans l'application, vous verrez vos propres dictées.

À me renvoyer : si une dictée n'apparaît pas, si la recherche sans accents échoue, ou si un export s'ouvre mal (avec le fichier exporté si possible).

### 4.6 Transcrire un fichier ou une vidéo YouTube (nouveau)
Rien à brancher : il suffit d'un fichier audio ou vidéo (MP3, WAV, M4A, MP4, MKV, MOV…) ou d'un lien YouTube. La transcription se fait sur votre PC ; Internet ne sert qu'à télécharger la vidéo YouTube et, **la première fois seulement**, les outils qui lisent les vidéos (ffmpeg, et pour YouTube yt-dlp et Deno, environ 200 Mo en tout).

1. **Modèles** : **Réglages → Gérer les modèles** → choisissez la langue parlée → *Tester mon PC* → *Choisir cette configuration*, puis téléchargez :
   - pour **Français** ou **Anglais** : **Silero VAD v6**, **Parakeet TDT v3** et **Qwen3-ASR 0.6B** (ce dernier vérifie les passages douteux ; sans lui la transcription marche quand même, en moins sûr) ;
   - pour **Français + anglais mélangés** : **Silero VAD v6** et **Qwen3-ASR 0.6B**.

   S'il en manque un, l'écran **Un fichier ou une vidéo** l'indique « manquant » et propose **Télécharger les modèles manquants**.
2. **Accueil → Un fichier ou une vidéo**.
3. Au choix :
   - **glissez un fichier** depuis l'Explorateur Windows sur la fenêtre, ou cliquez **Choisir un fichier** ;
   - **ou collez un lien YouTube** dans le champ « Lien d'une vidéo YouTube » (par exemple la vidéo de 13 minutes déjà essayée avec le kit de test).
4. Choisissez la **langue parlée** (par défaut, celle de votre configuration), puis cliquez **Transcrire**.

   **Lien YouTube : les sous-titres d'abord (nouveau).** La case « Utiliser les sous-titres de YouTube quand ils existent (beaucoup plus rapide) » est cochée par défaut. Si la vidéo a des sous-titres, l'application télécharge **seulement le fichier de sous-titres** (quelques secondes) : pas de vidéo, pas de transcription, et **pas besoin des modèles de transcription** (le bouton **Transcrire** reste actif même s'ils manquent). Ordre de préférence : les sous-titres écrits par l'auteur dans votre langue, puis les sous-titres automatiques de YouTube dans votre langue (jamais une traduction automatique), puis les sous-titres de l'auteur dans la langue de la vidéo. Sans sous-titres (ou si vous décochez la case), la vidéo est téléchargée et transcrite sur votre PC comme avant, avec un message qui le dit.
5. Suivez les étapes : *Téléchargement des outils* (la première fois), *Téléchargement de la vidéo* (YouTube), *Extraction du son*, *Chargement des modèles* (environ une minute la première fois), puis *Transcription* avec le pourcentage et le temps restant estimé. Les premiers passages s'affichent pendant la transcription. Essayez aussi **Annuler** en cours de route : l'écran doit dire « Transcription annulée ».
6. Avec les sous-titres, les étapes sont *Téléchargement des outils* (la première fois) puis *Sous-titres de YouTube* (le détail dit lesquels : « Sous-titres automatiques de YouTube (fr) » par exemple), et l'application ouvre directement le **compte rendu** de la vidéo (§ 4.7).
7. Sans sous-titres, à la fin : le titre, la durée, les chapitres (vidéos YouTube qui en ont), puis le texte, passage par passage, avec l'heure de début (0:00, 1:15…). La ligne **Source du texte** dit d'où vient le texte : « Sous-titres de l'auteur », « Sous-titres automatiques de YouTube » ou « Transcription locale ». **Tout copier** met le texte dans le presse-papier (collez-le dans le Bloc-notes pour vérifier). **Voir le compte rendu** ouvre la transcription enregistrée dans la **Bibliothèque**.

Ordre de grandeur mesuré sur un processeur à 4 cœurs : en **Français + anglais mélangés**, une vidéo de 10 minutes demande environ 5 minutes ; en **Français** sur un son propre, environ 1 minute (plus si le son est bruité, car les passages douteux sont vérifiés une seconde fois). La version carte graphique (§ 4.2) n'accélère pas encore cet écran.

À me renvoyer :
- pour un fichier et pour une vidéo YouTube : la durée de la vidéo, le temps total affiché à la fin (« Transcrit en … »), et une capture du résultat ;
- les passages mal transcrits (heure + ce qui a été dit réellement) ;
- tout message d'erreur (capture), en particulier si une étape reste bloquée ;
- pour une vidéo avec sous-titres : le temps total, la source affichée, et si le texte répète des phrases ou contient des balises bizarres (`<c>`, `&amp;`…).

### 4.7 Le résumé par IA locale (nouveau)
Le résumé est écrit **sur votre PC**, sans Internet, par le même moteur d'IA locale que le nettoyage de la dictée (§ 4.4).

1. **Ce qu'il faut** : dans **Réglages → Gérer les modèles**, le **Moteur d'IA locale (llama.cpp)** et un modèle de langue. Le plus léger, **Qwen3.5 2B** (1,3 Go), tient sur une carte graphique de 6 Go ; si votre configuration prévoit un modèle de résumé plus gros et qu'il est téléchargé, c'est lui qui est utilisé. S'il manque quelque chose, l'onglet **Résumé** le dit et propose **Télécharger le modèle** (qui ouvre l'écran « Modèles »).
2. **Le résumé démarre tout seul** après chaque import (vidéo YouTube, fichier audio ou vidéo) et après chaque réunion : l'application ouvre le compte rendu sur l'onglet **Résumé**, qui montre la progression. Si le moteur d'IA locale ou le modèle manque, l'écran **Importer** le dit **avant** de commencer (« Le résumé a besoin du moteur d'IA locale et du modèle Qwen3.5 2B (≈1,4 Go) ») avec un bouton **Télécharger** : les résumés en attente démarrent d'eux-mêmes à la fin du téléchargement. Pour une transcription plus ancienne : **Bibliothèque** → cliquez dessus → onglet **Résumé** → **Générer le résumé**.
3. Suivez la progression : *Démarrage de l'IA locale*, *Lecture de la partie 1 sur 6*… (une partie = environ 10 minutes de vidéo), *Rédaction du résumé*. **Annuler** arrête tout de suite.
4. À la fin : la vue d'ensemble, les points clés, les actions et décisions s'il y en a, et le **Déroulé** (une ligne par partie). Cliquez sur une heure (par exemple `10:30`) pour voir ce passage dans l'onglet **Transcription**. **Régénérer** refait le résumé. Le résumé est enregistré : il est aussi dans l'export Markdown.

Le résumé est en français ; si la langue choisie est l'anglais, il est en anglais. Ordre de grandeur : quelques minutes pour une vidéo d'une heure sur carte graphique, nettement plus sur processeur seul.

À me renvoyer : la durée de la vidéo, le temps du résumé, le modèle affiché pendant le calcul, une capture du résumé, et ce qui est faux ou manquant.

### 4.8 Une réunion (nouveau)
L'application enregistre **deux pistes séparées** : **votre voix** (le micro) et **les autres participants** (tout le son qui sort du PC : Teams, Meet, Zoom…). À la fin, elle transcrit les deux sur votre PC, met chaque phrase au bon nom (« Moi » ou « Participants »), enregistre la transcription dans la **Bibliothèque** et ouvre le **compte rendu**. Rien ne part sur Internet. Aucun « robot » ne rejoint la réunion.

Pendant la réunion, **pas de texte en direct** (pour ne pas ralentir le PC pendant l'appel) : l'écran montre seulement le temps écoulé et deux barres de niveau. La transcription commence quand vous cliquez **Terminer**.

**Ce qu'il faut** : les mêmes modèles que pour un fichier (§ 4.6, étape 1). Pour le compte rendu automatique : le moteur d'IA locale et un modèle de langue (§ 4.7). S'il manque des modèles, l'enregistrement fonctionne quand même : un message le signale, et après l'installation des modèles le bouton **Relancer la transcription** transcrit l'enregistrement gardé.

**Essai sans vraie réunion : une vidéo YouTube joue « l'autre participant ».**
1. Mettez de préférence un **casque ou des écouteurs** (sinon le micro entend aussi les haut-parleurs ; voir l'essai 3).
2. Ouvrez une vidéo YouTube de quelqu'un qui parle (une interview, un cours) dans le navigateur, mettez-la en pause.
3. **Accueil → Une réunion**. Vérifiez le titre (« Réunion du … »), choisissez le **micro** et la **langue parlée**. Si le micro choisi est un casque Bluetooth « mains libres » (AirPods…), un message orange prévient que votre voix sera moins bien transcrite.
4. Cliquez **Démarrer l'enregistrement**. La pastille rouge « Enregistrement · 00:00 » démarre.
5. Lancez la vidéo YouTube : la barre **Les participants (son de l'ordinateur)** doit bouger. Parlez de temps en temps **quand la vidéo est en pause** (par exemple « je propose qu'on envoie le devis à Paul avant vendredi ») : la barre **Votre voix** doit bouger.
6. Essayez **Mettre en pause** (pastille orange « En pause », le temps s'arrête, les barres retombent), puis **Reprendre**.
7. Après 3 à 5 minutes, cliquez **Terminer**. Étapes : *Chargement des modèles*, *Transcription de votre voix*, *Transcription des participants*, *Assemblage et enregistrement*, avec le pourcentage et le temps restant. **Annuler** arrête la transcription sans perdre l'enregistrement (**Relancer la transcription** la refait).
8. L'application ouvre le **compte rendu** : dans l'onglet **Transcription**, vos phrases sont au nom de **Moi**, celles de la vidéo au nom de **Participants**, dans l'ordre où elles ont été dites. Le résumé démarre tout seul si l'IA locale est installée (décisions, actions avec responsable et échéance, questions ouvertes).

**Essai 2 — une vraie visio** (Teams, Meet ou Zoom avec un collègue) : même chose, en prévenant les participants que la réunion est enregistrée.

**Essai 3 — sans casque** (son sur les haut-parleurs du PC) : le micro entend aussi la vidéo. Quand une même phrase est entendue sur les deux pistes, l'application ne la garde qu'une fois et l'indique dans un message (« … phrase(s) entendue(s) sur les deux pistes … »). Ce tri est simple : dites-moi si des phrases des participants restent au nom de « Moi ».

Les fichiers audio sont gardés (jamais écrasés) dans le dossier affiché à la fin (« Fichiers audio : … »), en général `C:\Users\<vous>\AppData\Roaming\…\meetings\reunion-<date>\` : `mic.wav` (votre voix), `system.wav` (les participants) et `manifest.json` (détails techniques). Les horaires de la transcription comptent depuis le début de l'enregistrement, pauses comprises.

À me renvoyer :
- la durée enregistrée, le temps de transcription affiché, une capture de l'écran pendant l'enregistrement (les deux barres) et du compte rendu ;
- les phrases mises au mauvais nom (heure + qui parlait vraiment), avec ou sans casque ;
- le dossier `reunion-<date>` zippé si quelque chose cloche (il ne contient que l'enregistrement de l'essai) ;
- tout message d'erreur (capture), en particulier si la barre **Les participants** ne bouge pas pendant la vidéo.

### 4.9 Les projets : digérer plusieurs vidéos et documents (nouveau)
Un **projet** rassemble des sources sur un même sujet (par exemple « UI design ») : vidéos YouTube, fichiers audio ou vidéo, PDF, Word (.docx), textes (.txt, .md), pages web et transcriptions de la bibliothèque. L'application lit chaque source **sur votre PC**, puis écrit une **fiche de cours** courte : l'essentiel d'abord, à lire en 5 minutes.

**Ce qu'il faut** : les modèles du § 4.6 pour les vidéos sans sous-titres et les fichiers audio, et l'IA locale du § 4.7 pour les résumés et la synthèse (si elle manque, le projet le dit et propose **Télécharger** ; les sources attendent puis reprennent seules).

1. **Projets** (menu de gauche) → tapez un nom (« UI design ») → **Créer**.
2. Onglet **Sources** : collez **plusieurs liens YouTube, un par ligne** (et/ou des liens de pages web) → **Ajouter**. Les liens refusés sont signalés un par un.
3. **Ajouter des fichiers** (choisissez plusieurs PDF, .docx, .txt, .md, audio ou vidéo) ou **glissez-déposez** des fichiers sur la fenêtre. **Depuis la bibliothèque** ajoute des transcriptions existantes (cases à cocher).
4. Chaque source affiche son état : *En attente*, *Transcription*, *Résumé*, *Prête* ou *Erreur* (avec le message et **Réessayer**). Une seule source est traitée à la fois ; le bandeau du haut montre l'étape et **Annuler**.
5. Quand les sources sont prêtes, l'onglet **Synthèse** montre, dans l'ordre :
   - **En 30 secondes** : 3 phrases avec l'essentiel ;
   - la **Carte des notions** : l'idée centrale, les notions essentielles (★) et les autres ;
   - 3 ou 4 **chapitres**, du plus important au moins important, avec une étiquette **Essentiel**, **Important** ou **Bon à savoir**. Un chapitre contient : « À retenir » (une phrase, avec « Dit par les 2 sources » quand c'est le cas), **Le principe**, **L'exemple**, parfois une **capture de la vidéo**, parfois **À éviter / À faire**, **À appliquer** (actions numérotées), **Détails** (cliquez pour ouvrir) et, à la fin, les **pastilles de source** : « ▶ Titre 3:07 » ouvre la transcription à ce moment, « p. 3 » renvoie à la page d'un document. Les chapitres « Bon à savoir » sont plus courts et plus discrets ;
   - **Ce que les sources disent ensemble** (2–3 lignes), la **Checklist pour passer à l'action** (cochez les cases : elles restent cochées) et la liste des **Sources**.
6. **Changer le niveau d'un chapitre** : cliquez sur son étiquette (Essentiel → Important → Bon à savoir → …). La fiche se réordonne tout de suite, sans rien réécrire, et votre choix est gardé même après **Régénérer**.
7. **Captures** : sous une image, **changer** prend un autre moment cité dans le chapitre, **retirer** l'enlève (« Ajouter une capture de la vidéo » la remet). Pour une vidéo YouTube, l'application télécharge seulement **3 secondes en basse qualité** autour du moment ; pour un fichier vidéo, elle lit le fichier. Pas d'image pour l'audio et les documents. Si la capture échoue, le chapitre n'a simplement pas d'image.
8. **Modèle** (sous le titre du projet, « Modèle : Équilibré (4B) ») : **Rapide (2B)**, **Équilibré (4B)** ou **Qualité (9B**, plus lent, peut tourner en partie sur le processeur). Seuls les modèles installés se choisissent ; les autres proposent **Télécharger**. Chaque ligne indique une durée estimée. Le choix sert au prochain **Régénérer** et aux nouvelles sources.
9. Onglet **Par source** : le résumé et les idées de chaque source, séparément. Menu **•••** → **Exporter en Markdown** : un fichier `.md` et ses images dans un dossier `<nom>_images` à côté.
10. Ajouter ou retirer une source met à jour la fiche sans relire les autres sources. **Régénérer** la réécrit à la demande ; le bandeau du haut montre l'étape (« Chapitre 2 sur 4… »).

Les pages web ne sont téléchargées **qu'au moment où vous les ajoutez** (texte lisible seulement, 8 Mo au plus) ; les documents sont lus sur votre PC.

À me renvoyer : le nombre et le type de sources, le modèle choisi et le temps total (comparé à l'estimation), une capture de la fiche, les chapitres mal classés (un détail marqué « Essentiel », ou l'inverse), les répétitions entre sections, les captures de vidéo absentes ou mal choisies, les points mal cités (mauvaise source, mauvais moment), et les fichiers PDF/Word qui n'ont pas pu être lus (message d'erreur).

### 4.10 Envoyer une synthèse vers Notion (nouveau)
C'est la seule fonction des projets qui utilise Internet, et **seulement quand vous cliquez**.

**Connecter Notion (une seule fois, 2 minutes)** :
1. Dans le navigateur, ouvrez `notion.so/profile/integrations` → **Nouvelle intégration** → un nom (« Transcript Anything »), votre espace de travail, type **Interne** → **Enregistrer**.
2. Copiez la **clé d'intégration interne** (elle commence par `ntn_`).
3. Dans Notion, ouvrez la page qui recevra les comptes rendus (par exemple « Veille ») → menu **•••** en haut à droite → **Connexions** → ajoutez votre intégration. Sans ce partage, l'application ne voit pas la page.
4. Dans l'application : **Réglages → Intégrations → Notion**, collez la clé → **Connecter**. La clé est rangée dans le **Gestionnaire d'identification de Windows** (jamais dans un fichier). Puis **Choisir la page** et choisissez la page partagée à l'étape 3.

**Envoyer** : dans un projet, onglet **Synthèse** → **Envoyer vers Notion** → **Envoyer vers Notion**. Une sous-page au nom du projet est créée : « En 30 secondes » en encadré, la carte des notions en liste, un titre par chapitre avec son niveau (⭐ Essentiel, 🔷 Important, 💬 Bon à savoir), « À retenir » en encadré, « À éviter / À faire », les actions, les **Détails** repliés, les captures de vidéo (envoyées à Notion), les liens vers les vidéos YouTube **au bon moment** (`&t=…`), la checklist en cases à cocher (vos cases déjà cochées le restent) et la liste des sources. Un message propose **Ouvrir dans Notion**. Si vous renvoyez le même projet plus tard, **la même page est mise à jour** (son contenu est remplacé). Si vous l'avez supprimée dans Notion, une nouvelle page est créée.

**Déconnecter** (Réglages → Intégrations) efface la clé du trousseau.

À me renvoyer : une capture de la page Notion obtenue, le temps d'envoi pour un gros projet, et tout message d'erreur (par exemple « Notion ne trouve pas cette page »).

## 5. En cas de problème
Faites une capture d'écran du message et envoyez-la dans la conversation.
