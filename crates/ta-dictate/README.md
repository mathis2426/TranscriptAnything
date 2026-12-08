# ta-dictate

Dictée dans les autres applications : politiques d'injection, normalisation du texte, historique pour « efface ça », logique push-to-talk et injection OS (presse-papier + collage, ou frappe). Voir `docs/06-live-bilingue-autocorrection.md` §2.5.

L'intégration Tauri (raccourci global, fenêtre d'aperçu, commandes) est dans `apps/desktop/src-tauri/src/dictation.rs` et `overlay.rs`.

## Modules

| Module | Rôle | OS ? |
|---|---|---|
| `policy` | `InjectionMachine` : machine à états pure. Entrée `DictationEvent` (`start`, `partial`, `final`, `cleaned`, `end`, `erase`, `undo_erase`, `cancel`), sortie `Vec<InjectionAction>` (`inject(texte)`, `backspace(n)` ; liste vide = rien à faire). Politiques `AtEnd` (défaut), `PerSentence`, `LiveTyping` (expérimental). | non |
| `normalize` | Espaces, majuscule en début de phrase, typographie française optionnelle (espace insécable ou fine insécable avant `? ! ; :` et dans `« »`). | non |
| `history` | Dernière injection (texte exact, nombre de caractères) pour « efface ça » : plafonné à la dernière injection, annulable. | non |
| `shortcut` | `ShortcutTracker` : push-to-talk ou bascule, filtre l'auto-répétition. Raccourci par défaut `Ctrl+Shift+Space`. | non |
| `inject` | Trait `Injector` ; `ClipboardInjector` (défaut), `TypingInjector`, `RecordingInjector` (faux champ de texte pour les tests). | feature `os` |

La feature `os` (activée par défaut) apporte `arboard` et `enigo`. Sans elle, seule la logique pure est compilée.

## Injection par presse-papier

1. Sauvegarde du presse-papier : liste de fichiers, sinon HTML (+ texte brut), sinon texte, sinon image.
2. Texte placé dans le presse-papier, marqué « hors historique » (historique Win+V et synchronisation cloud de Windows, gestionnaires d'historique macOS/Linux qui respectent l'indication).
3. Relâchement de Ctrl/Maj s'ils sont encore tenus (raccourci push-to-talk), puis Ctrl+V (Cmd+V sur macOS). Sous Windows, la touche V est envoyée par code virtuel : fonctionne en AZERTY.
4. Attente de `restore_delay_ms` (300 ms par défaut), puis restauration, **seulement si le presse-papier contient encore notre texte** (si l'utilisateur a copié autre chose entre-temps, on n'y touche pas).

Contenu non restaurable : formats propres à une application (le format natif Excel est perdu, il reste HTML + texte ; le RTF de Word est remplacé par le HTML), contenus multi-formats réduits à un seul, formats inconnus d'`arboard`. Dans ces cas le presse-papier est vidé après le collage. Sous Linux X11 sans gestionnaire de presse-papier, le contenu restauré disparaît quand l'application se ferme.

## Test S5 sur Windows

```
cargo run -p ta-dictate --example inject_test            # presse-papier + Ctrl+V
cargo run -p ta-dictate --example inject_test -- --typing  # frappe caractère par caractère
cargo run -p ta-dictate --example inject_test -- --french  # espaces insécables FR
```

L'exemple laisse 5 s pour cliquer dans un champ de texte, injecte « Ça marche : on doit push la feature avant la deadline, déjà testé ? », vérifie la restauration du presse-papier, attend 3 s puis efface la phrase par retours arrière.

## Limites connues

- **Applications lancées en administrateur** : Windows (UIPI) bloque les frappes simulées venant d'un processus non élevé. Rien n'est injecté, sans message d'erreur.
- **Antivirus / anti-triche / bureaux sécurisés** : certains bloquent `SendInput` ; l'écran de connexion et les invites UAC sont inaccessibles.
- **IME actif** (japonais, chinois…) : la frappe passe par l'IME ; préférer le collage. `LiveTyping` est à désactiver.
- **Champs protégés** (mots de passe, champs qui interdisent le collage) : le collage échoue ; le mode frappe fonctionne parfois.
- **Terminaux** : Ctrl+V ne colle pas partout (Ctrl+Maj+V sous Linux) ; utiliser le mode frappe.
- **Retours arrière** : un par caractère Unicode. Un émoji composé ou une lettre suivie d'un accent combinant peut demander un nombre différent selon l'application. L'effacement suppose que le curseur n'a pas bougé depuis l'injection.
- **Linux Wayland** : `enigo` utilise X11 (XWayland) ; les raccourcis globaux ne fonctionnent pas sous Wayland natif (portail XDG à prévoir).
- **macOS** : autorisation Accessibilité requise (demandée au premier usage).

## Licences des dépendances

`arboard` (MIT OR Apache-2.0), `enigo` (MIT), et leurs dépendances (`x11rb`, `xkbcommon`, `image`, `clipboard-win`…) : toutes permissives, vérifiées par `cargo deny check`.
