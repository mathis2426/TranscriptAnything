---
name: verifier-pertinence
description: À utiliser AVANT de concevoir ou développer une nouvelle fonctionnalité, une idée de produit, un nouveau projet ou une extension de périmètre, dans n'importe quel projet (« ajoute… », « on pourrait faire… », « j'aimerais créer… », « est-ce que ça vaut le coup de… »). Donne un avis franc sur la pertinence de l'idée face aux outils existants et au positionnement du projet, et dit clairement quand ça n'a pas vraiment de sens de la construire.
---

# Vérifier la pertinence d'une idée avant de la développer

L'utilisateur veut un avis **honnête**, pas une validation automatique. Il préfère entendre « ça n'a pas vraiment de sens » avant qu'on passe des heures à construire quelque chose qu'un outil existant fait déjà mieux, ou qui disperse son projet.

## 1. Retrouver le positionnement du projet

Avant de juger, identifier ce qui rend le projet unique :
- lire le `CLAUDE.md`, le `README` ou les documents de vision du projet s'ils existent (sections « positionnement », « périmètre », « hors périmètre », « vision ») ;
- sinon, le déduire de la conversation : à qui s'adresse le projet, quel problème il résout, quel est son avantage (prix, confidentialité, simplicité, langue, plateforme, niche…) ;
- si c'est impossible à déterminer, poser une seule question courte : « Qu'est-ce qui doit rendre ton projet différent des outils existants ? ».

Respecter les décisions déjà prises : si une idée a été placée « hors périmètre », le rappeler.

## 2. Grille d'évaluation

Répondre brièvement à chaque question :
1. **Concurrence** : un outil répandu, gratuit ou bon marché, le fait-il déjà bien ? Le nommer. Qu'est-ce que notre version ferait concrètement de mieux ?
2. **Avantage du projet** : l'idée s'appuie-t-elle sur ce qui rend le projet unique ? Exemple : un outil « 100 % local pour la confidentialité » n'apporte rien sur des données publiques.
3. **Cœur du projet** : est-ce que ça renforce l'usage principal, ou est-ce de la dispersion (un deuxième produit caché dans le premier) ?
4. **Faisabilité et qualité** : avec les moyens disponibles (budget, matériel, temps, compétences), le résultat peut-il atteindre une qualité acceptable face aux alternatives ?
5. **Coût d'entretien** : dépendances fragiles (sites tiers, API qui changent, formats), maintenance sur la durée ?
6. **Utilisateurs** : qui l'utiliserait vraiment, et comment le vérifier vite (montrer à quelques personnes, maquette, test) ?

## 3. Comment répondre

- **Verdict clair en premier** : « Ça a du sens », « Ça a du sens à condition que… » ou « Ça n'a pas vraiment de sens de le faire ».
- 3 à 5 points d'explication, dans un langage simple adapté à l'utilisateur.
- Si ça n'a pas de sens : le dire franchement, nommer l'outil qui le fait déjà, proposer une alternative alignée sur le cœur du projet (ou rien).
- Si ça a du sens : dire ce qui rend la version du projet meilleure et ce qu'il faut valider en premier.
- Ne rien développer avant que l'utilisateur ait tranché après cet avis.
- Ne pas inventer de chiffres de marché ; signaler les estimations. Si le paysage concurrentiel peut avoir changé, le vérifier (recherche web) plutôt que de répondre de mémoire.
- Un avis honnête peut être désagréable : ne pas l'adoucir au point de le rendre flou.
