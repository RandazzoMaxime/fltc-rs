# Travailler sur fltc-rs

Un compilateur Rust sans LLVM, appelé par `cargo ftlr`. Ce qu'il fait : [README.md](README.md). Ce qui vient : [ROADMAP.md](ROADMAP.md).
Comment il marche : [docs/how-it-works.md](docs/how-it-works.md). Les contrôles : [docs/ci.md](docs/ci.md).

## La boucle

1. **Choisir** : le dernier passage de nuit donne un score et les échecs groupés par cause (onglet Actions, workflow `Nightly`). Prendre la cause qui
   touche le plus de projets. Un programme faux passe avant un refus, un refus avant une lenteur.
2. **Reproduire** chez soi : `python3 tools/ecosystem.py run NOM`, puis réduire au plus petit programme qui montre la faute.
3. **Écrire l'essai d'abord** : un programme dans `tests/programs/src/bin/`, comparé à rustc par `cargo test`. Le voir échouer.
4. **Corriger la cause**, pas le projet.
5. **Vérifier** : `cargo fmt`, `cargo clippy --release --all-targets -- -D warnings`, `cargo test --release`, puis
   `python3 tools/changes.py --steps 40 --seed N --rustc 10` si la reprise après une modification est touchée.
6. **Garder le progrès** : `python3 tools/ecosystem.py accept DOSSIER` ne sait que monter.
7. **Une PR par sujet**, avec le score avant et après. L'étiquette `ecosystem` lance tous les projets sur la PR.

## Ce qui ne se fait pas

- Affaiblir un contrôle pour le faire passer : retirer un essai ou un projet, baisser `tools/ecosystem/expected.json` ou `tools/ci/port.json`,
  ajouter une exception sans sa raison. Un recul voulu se demande au mainteneur.
- Rendre un programme faux, ou cacher une erreur, pour aller plus vite : au moindre doute, la reprise refait tout.
- Reconnaître un projet par son nom dans le compilateur.
- Fusionner soi-même, pousser sur `main`, poser une étiquette de version.

## Dépôt public

- Aucun secret, aucun chemin de machine, aucun nom de projet privé, aucun lien vers une session d'agent : ni dans les fichiers, ni dans les messages
  de commit, ni dans les PR.
- Aucun fichier de Microsoft (CRT, SDK), ni dans le dépôt, ni dans un artefact.

## Style

- Code et commentaires en anglais, courts ; messages de commit, PR et documents du projet en français, à l'impératif pour les commits.
- `unsafe` seulement s'il le faut, avec `// SAFETY:`. Pas de nouvelle dépendance sans en parler.
