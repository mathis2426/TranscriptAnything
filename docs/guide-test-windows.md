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
| **Accueil → Une réunion** | Regarder l'aperçu, puis *Voir l'aperçu du compte rendu* | Un aperçu de la future présentation, marqué « Aperçu — bientôt disponible » : les noms et phrases sont des exemples, les boutons *Démarrer*, *Terminer* et *Exporter* sont grisés |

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
Une seconde version de l'application utilise la carte graphique NVIDIA pour la dictée en direct en **français + anglais mélangés**, avec le modèle **Kyutai**, plus précis sur ce mélange. Elle convient aux cartes **NVIDIA GeForce RTX série 30 ou plus récentes** (par exemple la RTX 3060 de votre portable). Sur une carte plus ancienne, elle reprend d'elle-même le modèle habituel (Nemotron) et l'indique.

1. **Mettez à jour le pilote NVIDIA** : application *NVIDIA App* (ou *GeForce Experience*) → *Pilotes* → *Rechercher les mises à jour*. Il faut un pilote récent (version 560 ou plus).
2. Sur la page **Artifacts** (§ 1), téléchargez **transcript-anything-windows-x64-gpu-setup**. Le fichier est gros (plusieurs centaines de Mo) car il contient les bibliothèques de NVIDIA. S'il n'apparaît pas, la fabrication de cette version (encore expérimentale) a échoué : dites-le-moi.
3. Décompressez-le et lancez `Transcript Anything GPU_…_x64-setup.exe`, en passant l'avertissement de Windows comme au § 2. Elle s'installe **à côté** de la version normale, sous le nom **Transcript Anything GPU** ; la barre de titre indique « version carte graphique (NVIDIA) ». Les deux versions partagent les modèles et les réglages : n'en ouvrez qu'une à la fois.
4. **Réglages → Gérer les modèles** → langue **Français + anglais mélangés** → *Tester mon PC* → *Choisir cette configuration* (Équilibré).
5. Téléchargez les modèles demandés : **Kyutai STT 1B (en_fr)** (le plus gros, environ 2 Go, 4 fichiers ; l'écran affiche une estimation), **Silero VAD v6** et **Qwen3-ASR 0.6B**. Nemotron n'est demandé que si la carte graphique ne peut pas servir.
6. **Accueil → Une dictée** → mode **Micro réel** → langue parlée **Français + anglais mélangés** → activez **Dicter avec le raccourci**. Le **premier** chargement peut prendre plusieurs minutes : la carte graphique prépare ses programmes une fois pour toutes. Les fois suivantes, c'est bien plus rapide.
7. Dans **Modèles nécessaires**, Kyutai doit apparaître avec la mention « Sur la carte graphique (NVIDIA GeForce RTX 3060 Laptop GPU · bf16) ». Testez ensuite comme au § 4.1 (étapes 4 à 6), en mélangeant français et anglais.

**Si ça ne marche pas**, envoyez-moi :
- une capture de l'écran **Dictée** (liste **Modèles nécessaires** et message éventuel). Si Nemotron s'affiche avec « À la place de « Kyutai… » : carte graphique non utilisable : … », la fin de la phrase donne la raison (mémoire, pilote trop ancien…) ;
- si l'application ne s'ouvre pas du tout (message sur un fichier `.dll` manquant, par exemple `nvcuda.dll`) : une capture du message. En attendant, utilisez la version normale ;
- en option, pendant une dictée : *Gestionnaire des tâches* → *Performances* → *GPU NVIDIA* : une capture montrant l'utilisation et la « mémoire GPU dédiée ».

### 4.3 Transcrire un fichier ou une vidéo YouTube (nouveau)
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
5. Suivez les étapes : *Téléchargement des outils* (la première fois), *Téléchargement de la vidéo* (YouTube), *Extraction du son*, *Chargement des modèles* (environ une minute la première fois), puis *Transcription* avec le pourcentage et le temps restant estimé. Les premiers passages s'affichent pendant la transcription. Essayez aussi **Annuler** en cours de route : l'écran doit dire « Transcription annulée ».
6. À la fin : le titre, la durée, les chapitres (vidéos YouTube qui en ont), puis le texte, passage par passage, avec l'heure de début (0:00, 1:15…). **Tout copier** met le texte dans le presse-papier (collez-le dans le Bloc-notes pour vérifier). **Exporter** est grisé : il arrive bientôt, comme l'enregistrement dans la **Bibliothèque**.

Ordre de grandeur mesuré sur un processeur à 4 cœurs : en **Français + anglais mélangés**, une vidéo de 10 minutes demande environ 5 minutes ; en **Français** sur un son propre, environ 1 minute (plus si le son est bruité, car les passages douteux sont vérifiés une seconde fois). La version carte graphique (§ 4.2) n'accélère pas encore cet écran.

À me renvoyer :
- pour un fichier et pour une vidéo YouTube : la durée de la vidéo, le temps total affiché à la fin (« Transcrit en … »), et une capture du résultat ;
- les passages mal transcrits (heure + ce qui a été dit réellement) ;
- tout message d'erreur (capture), en particulier si une étape reste bloquée.

## 5. En cas de problème
Faites une capture d'écran du message et envoyez-la dans la conversation.
