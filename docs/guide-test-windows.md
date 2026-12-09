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
| `1-tester-mon-pc.bat` (remplacé par l'écran **Modèles → Tester mon PC** de l'application) | 10 s | Carte graphique, mémoire, réglages proposés | Le fichier `rapport-materiel.json` |
| `2-test-dictee.bat` | 1 min | L'application sait écrire puis effacer dans Bloc-notes, Word, Teams… | Pour chaque application : OK / partiel / rien |
| `3-test-enregistrement-2min.bat` | 2 min | Enregistrement simultané du micro et du son du PC | « Les deux fichiers s'écoutent bien » ou non |
| `4-test-visio-30min.bat` | 30 min | Le vrai cas : une visio Teams/Meet/Zoom | Le fichier `manifest.json` |
| `5-test-ia-locale.bat` | 10 min | L'IA locale (optionnel, plus technique) | Le texte affiché à la fin |
| `6-test-youtube.bat` | 3 min | Téléchargement des outils vidéo, puis du son d'une vidéo YouTube (collez son adresse quand on vous la demande) | Le fichier `media-lab\rapport-media.json` |

## 4. Ce que vous pouvez tester dans l'application
| Écran | À faire | Ce qui doit se passer |
|---|---|---|
| **Dictée** → bouton *Simuler* | Regarder la démo, essayer le curseur de latence | Le texte apparaît en gris, se corrige, puis se nettoie (« lundi, non pardon, mardi » → « mardi ») |
| **Modèles** → *Tester mon PC* | Choisir la langue parlée, cliquer « Tester mon PC » | Votre matériel en mots simples, puis 1 à 3 choix (Léger / Équilibré / Qualité). Un choix grisé explique pourquoi il n'est pas disponible. |
| **Modèles** → *Choisir cette configuration* puis *Télécharger* | Accepter la licence, lancer un téléchargement, essayer *Annuler* puis *Reprendre* | La barre avance, la reprise repart là où elle s'était arrêtée, l'état passe à « Prêt » |
| **Réglages** | Changer de thème | Clair / sombre |

Les vrais moteurs (transcription, IA) arriveront au fil de la phase 1. Ce guide sera complété à chaque nouvel essai : capture du son d'une visio, raccourci de dictée, calibrage « Tester mon PC ».

### 4.1 La vraie dictée (nouveau)
Il faut un micro (écouteurs avec micro, casque ou webcam).

1. **Modèles** → choisissez la langue **Français** → *Tester mon PC* → *Choisir cette configuration*.
2. Téléchargez les 3 modèles demandés : **Silero VAD v6**, **Nemotron 3.5 streaming**, **Parakeet TDT v3** (environ 1,5 Go au total). L'application les décompresse toute seule. La liste de l'écran **Modèles** contient d'office tous les modèles dont la dictée a besoin, même ceux hors configuration (détection de la parole, remplaçant d'un modèle pas encore pris en charge en direct). S'il en manque un, l'écran **Dictée** l'indique « manquant » et propose le bouton **Télécharger les modèles manquants**, qui ouvre l'écran **Modèles**.
3. **Dictée** → mode **Micro** → profil **Français** → activez **Dictée active**. Attendez « Prêts » (environ une minute la première fois).
4. Cliquez **Tester**, parlez quelques phrases, puis **Arrêter** : le texte apparaît en gris, se corrige, puis se nettoie. Rien n'est tapé ailleurs.
5. Ouvrez le **Bloc-notes**, cliquez dedans, **maintenez le raccourci** affiché à l'écran (Ctrl+Maj+Espace par défaut), parlez, relâchez : le texte s'écrit dans le Bloc-notes.
6. Essayez une correction (« rendez-vous lundi non pardon mardi ») et « efface ça » au début d'une dictée (efface la dictée précédente).

À me renvoyer : ce qui marche ou non à chaque étape, et une phrase dictée telle qu'elle apparaît. Pour l'instant, le mélange français/anglais est moins bon (le petit modèle peut traduire au lieu de transcrire) : testez d'abord en français.

## 5. En cas de problème
Faites une capture d'écran du message et envoyez-la dans la conversation.
