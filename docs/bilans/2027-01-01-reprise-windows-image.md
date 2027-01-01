# Bilan du 01.01.2027 (2) : reprise des builds Windows, image plus petite

Suite du [bilan du matin](2027-01-01-champs-clippy-windows.md). Même machine (VM Linux x86-64, 4 cœurs, 15 Go), même app (999 crates, profil `dev`), ftlr construit par `tools/pgo.sh`, charge 1 à 2.

## Builds Windows après une modification

Cible `x86_64-pc-windows-msvc`, depuis Linux, avec `cargo xwin env`. Avant ce lot, chaque build refaisait tout.

| Changement | Avant | Maintenant |
|---|--:|--:|
| Corps d'une fonction, répété | 93 s | 1,3 à 1,9 s |
| Fonction, constante, signature, `use`, struct et enum ajoutés | 93 s | 1,6 à 2,9 s |
| Champ, `impl`, valeur de constante, type d'un champ | 93 s | 2,9 à 3,9 s |
| Champ retiré, `impl` de trait, variante | 93 s | 2,3 à 3,3 s |
| `derive` ajouté | 93 s | 25 à 32 s |
| Premier build, avec l'image à écrire (1 passage) | 93 s | 116 s |

Deux séries enchaînées ; la première modification après un build long prend 8 s, le temps de relire l'image. Les temps de rustc après une
modification n'ont pas été mesurés pour cette cible.

Comment : les objets des builds précédents sont reliés tels quels, l'ancien code saute vers le nouveau dans le `.exe`, et cargo n'est plus
appelé quand seuls des `.rs` ont changé, aussi avec `--target`. La liaison prend environ 0,5 s ; écrire dans le `.exe` sans relier n'est
pas fait.

## Image de reprise

| | Avant | Maintenant |
|---|--:|--:|
| Taille sur le disque, app Linux | 5,4 Go | 4,7 Go |
| Place exigée, premier build | 10 Go | 6,9 Go (mesurée avant la baisse de taille) |
| Mémoire au plus haut, premier build | 6,9 à 7,0 Go | 6,5 à 6,6 Go |
| Premier build, Linux, un passage par version | 93 s | 104 s |
| Build après une modification, Linux | 0,46 à 0,48 s | 0,46 à 0,49 s |

Le bilan précédent disait 7,3 Go pour l'image : sa mesure directe donne 5,4. **L'objectif de moitié n'est pas atteint.** Ce qui a été gagné
était une fuite : les copies de travail de l'optimiseur restaient dans l'image. Quand la place manque, ftlr le dit, avec ce qu'il faut.
Avec deux versions de l'image le temps de remplacer l'ancienne, il faut compter environ 10 Go libres au plus haut.

Écarté : compresser l'image. Elle tomberait à 2,4 Go, mais un build après une modification en lit 1,2 Go, soit environ 0,8 s de plus
(estimation) pour 0,5 s aujourd'hui.

## Erreurs trouvées en chemin, et corrigées

- Une panique qui traversait une fonction de C (`qsort`) ne détruisait pas les valeurs de la fonction Rust appelante, sous Linux aussi.
- Sans cargo, un fichier hors du paquet, surveillé par le `build.rs` d'une dépendance de macro, pouvait changer sans être vu : le programme
  restait l'ancien. Déjà vrai dans la version du matin.

## Vérifié

- App `-msvc` après sept changements posés sur place : deux écrans identiques au pixel près à l'app de rustc, sous Wine.
  App Linux : identique aussi.
- Programmes d'essai comparés à rustc sous Wine : 158 sur 158 en `-msvc`, 159 sur 159 en `-gnu`.
- Environ 2 000 changements au hasard sur les trois cibles, 0 différence de reprise. Le juge a vu les trois sortes de fautes mises exprès.
- La suite du dépôt passe ; empreinte du rejeu `0f9e96428537dc27` (elle change à cause de la première correction ci-dessus).

## Non vérifié

Un vrai Windows, et WSL : surtout un `.exe` encore ouvert, que Windows refuse de remplacer et que Wine laisse remplacer.

## Suite proposée

1. `derive` ajouté ou type neuf avec un `derive` : 25 à 30 s, le dernier cas lent courant.
2. Essai sur un vrai poste Windows.
3. Image : ne plus garder le texte et les arbres des crates de crates.io, environ 1 Go à étudier.
