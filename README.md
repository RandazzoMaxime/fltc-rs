# fltc-rs

Un compilateur Rust sans LLVM, pour construire de grandes apps plus vite pendant le développement.

La base est [ftlr](https://github.com/netrondev/ftlr) (commit `8da3080`) : un front-end Rust complet, proc macros comprises, et un
back-end porté de [FTLC](https://github.com/rysana-os/ftlc). Ce dépôt y ajoute la vitesse après une modification, ses propres
`check` et `clippy`, et les programmes pour Windows.

## Chiffres

App de bureau de 999 crates, avec interface et rendu sur GPU, profil `dev`. VM Linux x86-64, 4 cœurs, 15 Go, rustc 1.101.0. « En haut »,
« au milieu », « en bas » : une crate dont 1, 27 ou 128 autres dépendent.

| Construire | rustc | ftlr | Gain |
|---|--:|--:|--:|
| À froid | 520 s | 93 à 104 s | ×5 |
| Dans un worktree neuf | 520 s | 23 s | ×23 |
| Corps d'une fonction changé, en haut | 6,5 s | 0,46 s | ×14 |
| Au milieu | 10,7 s | 0,49 s | ×22 |
| En bas | 25 s | 0,48 s | ×52 |
| Pour Windows (`-msvc`), à froid | 376 s | 93 s | ×4 |
| Pour Windows (`-msvc`), corps changé | non mesuré | 1,3 à 1,9 s | |

| Vérifier | cargo | ftlr | Gain |
|---|--:|--:|--:|
| `check` à froid | 159 s | 68 s | ×2,3 |
| `check`, corps changé, en haut / au milieu / en bas | 1,7 / 3,7 / 7,9 s | 0,2 s | ×9 / ×18 / ×38 |
| `clippy` à froid | 155 s | 57 s | ×2,7 |
| `clippy`, corps changé, en haut / en bas | 2,2 / 11 s | 0,38 / 0,30 s | ×6 / ×36 |

Ajouter une fonction, une struct, un champ ou un bloc `impl` prend 0,6 à 4 s en build et 1 s au plus en `check`. Ajouter un `derive`
prend encore 20 à 40 s en build.

**Vérifié.** L'app s'ouvre, avec des écrans identiques au pixel près à ceux du binaire de rustc, sous Linux et sous Wine. Ses 3 323 tests
passent. Environ 4 000 changements au hasard, comparés à un build complet : 0 différence. `clippy` retrouve 723 des 731 avertissements
que le vrai donne pour ces règles, sans en ajouter.

**Limites.** `check` ne refuse que 62 % des programmes faux des tests de rustc. Rien n'a encore tourné sur un vrai Windows. Pas
d'informations de débogage. L'image qui permet de repartir pèse 4,7 Go pour cette app et demande jusqu'à 10 Go libres.

Mesures à froid : un à cinq passages. Méthode et détail : [31.12.2026](docs/bilans/2026-12-31-grande-app.md),
[01.01.2027](docs/bilans/2027-01-01-champs-clippy-windows.md) et [sa suite](docs/bilans/2027-01-01-reprise-windows-image.md).

## Utiliser

    cargo install --profile dist --path crates/cargo-ftlr     # Rust 1.101 ou plus récent, Linux x86-64
    cargo ftlr build                                          # dans le dossier d'une app ; aussi run, test, check, clippy

- `tools/pgo.sh` donne un compilateur environ 18 % plus rapide.
- `cargo ftlr check` prend la place de `cargo check` pendant le travail, emprunts compris ([docs/check.md](docs/check.md)), et
  `cargo ftlr clippy` celle de `cargo clippy`, avec 587 règles ([docs/clippy.md](docs/clippy.md)). Les vrais restent nécessaires avant de
  fusionner, et ce qui est livré se construit avec rustc.
- Depuis Linux ou WSL, `--target x86_64-pc-windows-msvc` ou `-gnu` donne un `.exe` ([docs/windows.md](docs/windows.md)).

Sur 50 projets open source connus, 230 niveaux sur 250 donnent la même chose que rustc (01.01.2027, [docs/ci.md](docs/ci.md)).

La suite : [ROADMAP.md](ROADMAP.md). Fonctionnement : [docs/how-it-works.md](docs/how-it-works.md). Mode d'emploi d'origine : [docs/README-ftlr.md](docs/README-ftlr.md).
Licences : [NOTICE.md](NOTICE.md).
