# Bilan du 01.01.2027 : champs, blocs `impl`, clippy, worktrees, Windows

Suite du [bilan du 31.12](2026-12-31-grande-app.md). Même machine (VM Linux x86-64, 4 cœurs, 15 Go), même app (999 crates,
profil `dev`), ftlr construit par `tools/pgo.sh`, machine au repos. Les temps de rustc sont ceux du 31.12, ceux de clippy du même soir.

## Vitesse

| | rustc, cargo | ftlr le 31.12 | ftlr maintenant | Gain sur rustc |
|---|--:|--:|--:|--:|
| Build à froid (1 passage) | 520 s | 99 s | 93 s | ×5,6 |
| Build, worktree neuf (1 passage) | 520 s | 75 s | 23 s | ×23 |
| Build, corps changé en haut / au milieu / en bas des crates | 6,5 / 10,7 / 25 s | 0,49 / 0,47 / 0,46 s | 0,44 / 0,49 / 0,45 s | ×15 / ×22 / ×56 |
| clippy à froid (1 passage) | 155 s | | 57 s | ×2,7 |
| clippy, corps changé en haut / en bas | 2,2 / 11 s | | 0,38 / 0,30 s | ×6 / ×36 |

L'objectif de ×10 reste manqué à froid, et pour clippy dans une crate du haut. Dans un worktree neuf, la première modification prend 7 s
(image relue du disque), les suivantes environ 1,5 s.

Autres changements, enchaînés. Build : de 2 à 3 séries, le disque presque plein pendant les deux dernières. Check : 2 séries.

| Changement | Build le 31.12 | Build | Check |
|---|--:|--:|--:|
| Fonction, constante ajoutée ; appel | 0,6 à 0,7 s | 0,6 à 1,1 s | 0,3 à 0,4 s |
| Signature changée, `use` ajouté | 1,0 s | 0,9 à 2,3 s | 0,4 à 0,5 s |
| Struct et enum ajoutés | 1,0 s | 1,6 à 1,9 s | 0,6 s |
| Champ ajouté, retiré, d'un autre type | 22 à 39 s | 0,9 à 4,3 s | 0,7 à 1,0 s |
| Bloc `impl` ajouté | 22 à 39 s | 1,5 à 3,8 s | 1,0 s |
| Valeur d'une constante | | 1,6 à 3,9 s | 1,0 à 1,1 s |
| `impl Neg for S` ajouté | | 2,1 à 2,6 s | 0,7 s |
| Variante ajoutée à un enum | | 2,0 à 2,5 s (7,2 s une fois) | 0,7 s |
| `impl Display for S` ajouté | | 26 s | non mesuré |
| `derive` ajouté, ou type neuf avec un `derive` | | 21 à 39 s | 5 s |

## clippy

587 règles ([liste](../clippy-rules.md)). Sur l'app, 723 des 731 avertissements que le vrai clippy donne pour ces règles, 0 en trop, 1
d'une règle que nous n'avons pas. Il manque `explicit_auto_deref` (3), `dead_code` (2), et trois isolés.

## Windows

`cargo ftlr build` construit l'app entière pour `x86_64-pc-windows-msvc` et pour `-gnu`. Cible vide, machine
au repos, un passage, rustc sans informations de débogage :

| | rustc | ftlr | Gain |
|---|--:|--:|--:|
| `-msvc` | 376 s | 93 s | ×4,0 |
| `-gnu` | non mesuré | 74 s | |

Sous Wine, avec Vulkan logiciel, deux écrans sont identiques au pixel près à ceux du binaire `-msvc` de rustc.
Programmes d'essai qui font ce qu'ils font avec rustc : 157 sur 157 en `-msvc`, 158 sur 158 en `-gnu` ; 3 et 4 sont écartés, raisons dans
[windows.md](../windows.md).

## Vérifié

- 3 323 tests des crates de l'app passent, 0 échec (code du soir, avant l'ajout des variantes et des dernières règles).
- Capture de l'app identique au pixel près après les changements posés sur place, et construite dans un worktree neuf.
- `tools/changes.py` : environ 2 100 changements au hasard, dont champs, `impl`, closures et variantes, comparés à un build complet et pour une partie à rustc : 0 différence.
- Une seconde app de bureau compile (2 min 07), s'ouvre, et `check` ne trouve d'erreur dans aucune des deux.
- La suite du dépôt passe.

## Limites

- Windows : rien n'a tourné sur un vrai Windows, et les paniques au milieu de code C++ de Microsoft y sont le premier point à essayer.
  La reprise après une modification est venue ensuite, voir le [bilan (2)](2027-01-01-reprise-windows-image.md). En `-msvc`, les traces de pile n'ont pas de noms de fonctions. ftlr lui-même tourne sous Linux
  ou WSL.
- Chemin lent : `derive`, variante retirée ou changée, `impl` retiré, et les traits dont les méthodes sont appelées partout (`Display`,
  `Clone`, `Default`).
- `check` et clippy ne voient pas tout : les vrais restent les juges avant de fusionner.
- `cargo ftlr build` ne refuse pas un `match` incomplet ; `check` le dit.
- L'image de reprise demande 10 Go libres (moins depuis, voir le bilan (2)). Sans cette place, un changement lent rend lents tous les suivants.

## Suite proposée

1. Type neuf avec `derive`, et `derive` ajouté : le cas lent le plus courant.
2. Windows : essayer le `.exe` sur un vrai poste.
3. À froid : typage et génération sur plusieurs fils.
