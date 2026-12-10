---
name: verifier-pertinence
description: À utiliser AVANT de concevoir ou développer toute nouvelle fonctionnalité, idée de produit ou extension de périmètre de Transcript Anything (« ajoute… », « on pourrait faire… », « j'aimerais que l'app… »). Donne un avis franc sur la pertinence de l'idée au regard du positionnement du produit et des outils existants, et dit clairement quand ça n'a pas de sens de la construire.
---

# Vérifier la pertinence d'une idée avant de la développer

Le propriétaire du projet veut un avis **honnête**, pas une validation automatique. Il préfère entendre « ça n'a pas vraiment de sens » avant qu'on passe des heures à développer quelque chose qu'un outil existant fait déjà mieux.

## Positionnement du produit (référence)

Transcript Anything se concentre sur :
1. **La dictée** (voix → texte dans n'importe quel logiciel, FR/EN mélangés).
2. **Les réunions** (enregistrement micro + son de l'ordinateur, transcription, compte rendu).
3. **La confidentialité** : tout reste sur l'ordinateur, aucun envoi dans le cloud. C'est l'avantage décisif face aux outils en ligne.

Cible : professionnels francophones sous Windows avec des contraintes de confidentialité (juridique, santé, RH, finance, conseil, secteur public).

Retiré volontairement (décision du 10/12/2026) : résumé de vidéos YouTube et projets multi-sources. Raison : contenu public, donc le « 100 % local » n'apporte rien, et NotebookLM le fait déjà gratuitement, plus vite et mieux.

## Grille d'évaluation (à appliquer à chaque idée)

Répondre à ces questions, brièvement :
1. **Confidentialité** : les données traitées sont-elles privées ou sensibles ? Si elles sont publiques (vidéo YouTube, article web…), le local n'apporte presque rien.
2. **Concurrence** : un outil répandu, gratuit ou bon marché, le fait-il déjà bien (NotebookLM, Otter, Fireflies, tl;dv, Wispr Flow, MacWhisper, Granola, ChatGPT/Claude…) ? Si oui, qu'est-ce que notre version ferait de mieux, concrètement ?
3. **Cœur du produit** : est-ce que ça améliore la dictée, les réunions ou la confidentialité ? Sinon, c'est de la dispersion.
4. **Limites techniques locales** : un petit modèle sur une carte de 6 Go peut-il produire une qualité acceptable face aux outils en ligne ? À quel coût en temps ?
5. **Coût d'entretien** : dépendances fragiles (sites tiers, API qui changent, formats) ?

## Comment répondre

- Donner un **verdict clair** en premier : « Ça a du sens », « Ça a du sens à condition que… » ou « Ça n'a pas vraiment de sens de le faire ».
- Expliquer en 3 à 5 points, en français simple (le propriétaire n'est pas développeur).
- Si ça n'a pas de sens : le dire franchement, nommer l'outil existant qui le fait déjà, et proposer une alternative alignée sur le cœur du produit (ou rien).
- Si ça a du sens : dire ce qui rend notre version meilleure et ce qu'il faut valider.
- Ne pas développer avant que le propriétaire ait tranché après cet avis.
- Ne pas inventer de chiffres de marché : dire ce qui est une estimation.
