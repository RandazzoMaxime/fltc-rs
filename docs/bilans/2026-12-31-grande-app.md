# Bilan du 31.12.2026 : une grande app compilée sans LLVM

Machine de mesure : VM Linux x86-64, 4 cœurs, 15 Go. App : une app de bureau de 999 crates, avec interface et rendu sur GPU, profil `dev`, une mesure à la fois, machine au
repos. Script : `bench/app.py`. rustc 1.101.0. ftlr construit par `tools/pgo.sh`.

## Vitesse

| Build | rustc | ftlr au départ | ftlr maintenant | Gain sur rustc |
|---|--:|--:|--:|--:|
| À froid, rien en cache | 520 s | 143 s | 99 s (79 à 108) | ×5,2 |
| Worktree neuf | 520 s | 143 s | 75 s | ×6,9 |
| Modification en haut (1 crate au-dessus) | 6,5 s | 3,6 s | 0,49 s | ×13 |
| Modification au milieu (27 au-dessus) | 10,7 s | 7,3 s | 0,47 s | ×23 |
| Modification en bas (128 au-dessus) | 25,0 s | 21,4 s | 0,46 s | ×54 |
| Sans changement | 0,67 s | 0,61 s | 0,04 s | ×17 |

Modifications : le corps d'une fonction change ; médiane de 5 tours pour ftlr, de 3 pour rustc. À froid : médiane de 5 passages pour
ftlr, un seul pour rustc. Worktree neuf (`target` vide, macros et C repris de `~/.cache/ftlr`) : 2 passages. **L'objectif de ×10 est
atteint après une modification, pas à froid.**

Autres changements, enchaînés sur la même app, avec ftlr seul (rustc non mesuré pour eux) :

| Changement | build | check |
|---|--:|--:|
| `render` qui rend `impl IntoElement` | 0,4 s | 0,3 s |
| Fonction ou constante ajoutée, puis appelée | 0,6 à 0,7 s | 0,3 à 0,4 s |
| Signature changée, avec son appel | 1,0 s | 0,5 s |
| `use` ou struct ajoutés | 1,0 s | 0,5 à 0,7 s |
| Champ de struct, bloc `impl` ajouté | 22 à 39 s | 5 à 11 s |

| `check` | `cargo check` | `cargo ftlr check` | Gain |
|---|--:|--:|--:|
| À froid | 159 s | 68 s | ×2,3 |
| Modification en haut | 1,7 s | 0,19 s | ×9 |
| Modification au milieu | 3,7 s | 0,20 s | ×18 |
| Modification en bas | 7,9 s | 0,21 s | ×38 |

## Ce qui est vérifié

- L'app s'ouvre sous Xvfb et lavapipe ; sa capture d'accueil est identique au pixel près à celle du binaire de rustc, aussi après sept
  changements posés sur place (corps, fonction, constante, signature, `use`, struct).
- 3 323 tests des crates de l'app passent, 0 échec, avec `--test-threads=1`.
- La suite du dépôt passe. `tools/changes.py` : environ 440 changements au hasard, comparés à un build complet et, un sur six à dix, à
  rustc : 0 différence.
- Une seconde app de bureau compile et s'ouvre.
- `check` : aucun faux refus sur les 226 crates locales de l'app ni sur les 50 de la seconde. Sur les tests de rustc, 2 faux refus pour
  4 100 programmes corrects ; sur 7 080 programmes faux, 62 % refusés, dont 50 % avec le code et la ligne de rustc.

## Où passe le temps

- À froid : 25 à 35 s avant l'app (macros, scripts de build), puis environ 70 s pour elle : chargement 9 s, résolution 2,5 s, typage et
  génération 35 s sur un seul fil, optimiseur 20 s.
- Après une modification : compilateur environ 0,15 s, écriture dans le programme 0,03 s (la liaison prenait 0,33 s), le reste autour.

## Pistes, par gain attendu

1. À froid : typage et génération sur plusieurs fils. C'est le seul gros morceau restant ; il demande de revoir le cœur de ftlr.
2. Champs de structs et blocs `impl` ajoutés : aujourd'hui toute la chaîne de crates est refaite.
3. `check` : les erreurs manquées, et environ 300 faux refus dans les crates de crates.io, qu'il ne vérifie pas d'ordinaire.

## Essayé et écarté

- Optimiser des fonctions pendant que d'autres sont encore générées : aucun gain mesuré, 450 lignes. Non fusionné.
- Typer les corps d'avance dans des copies du processus (`fork`) : mesuré, non écrit. Le fil principal passe 9,7 à 11,2 s dans
  `Cx::tree` (deux rejeux, machine chargée) pour 135 000 corps. Retaper aussitôt le même corps, tout étant déjà lu, ne prend que
  5,2 s sur 9,7 : le reste est la lecture à la demande des signatures et des impls, que le fil principal referait sans doute en
  abaissant. Les corps sans autre effet de bord que leurs fermetures (98 %) en font 3,1 s. Soit quelques secondes sur 100 au mieux,
  avant le coût de l'arrivée et le partage des cœurs avec l'optimiseur.

## Limites

Linux x86-64 seulement. Pas d'informations de débogage. `check` laisse passer des erreurs : `cargo check` reste le juge avant de
fusionner. L'image gardée pour repartir pèse 7,3 Go par programme et demande 10 Go libres. Les crates en `opt-level` 0 ou 1 sont peu optimisées (`FTLR_OPT=full` pour
tout optimiser). Une fonction refaite sur place a deux adresses : du code qui compare des pointeurs de fonction peut le voir.
