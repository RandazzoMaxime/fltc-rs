# Banc d'essai sur des projets open source

`tools/ecosystem.py` construit des projets connus avec ftlr et compare chaque étape à rustc. Il donne un score, qui ne doit que monter.

## Lancer

`cargo-ftlr` (à jour), `cargo` et `rustc` viennent du `PATH`. Linux x86-64, Python 3.11, `git`, un compilateur C et les bibliothèques que
demandent les projets.

    tools/ecosystem.py list                          # les projets
    tools/ecosystem.py run ripgrep                   # un projet ; sans nom, tous
    tools/ecosystem.py run --shard 2/6               # un lot sur six (les lots commencent à 1)
    tools/ecosystem.py report target/ecosystem --markdown rapport.md

`run` écrit dans `--out` (par défaut `target/ecosystem`) et travaille dans `--work` (par défaut `$TMPDIR/ftlr-ecosystem-UID`), qui ne
doit pas être sous un projet Cargo. Les sources et les builds d'un projet sont effacés après lui, sauf avec `--keep`. Le code de retour est 2
si un projet n'a pas pu être préparé (réseau, dépôt).

## Lire le score

Cinq niveaux par projet, indépendants :

| Niveau | Réussi si |
|---|---|
| `check` | `cargo ftlr check` (tests compris) accepte ce que `cargo check` accepte |
| `build` | programmes et tests se construisent |
| `smoke` | un petit programme donne la même sortie et le même code qu'avec rustc |
| `test` | chaque test qui passe avec rustc passe, sous le même nom |
| `edit` | après une modification d'un corps de fonction, puis après retour en arrière : même résultat |

Score = niveaux réussis / niveaux jugés. `–` (sauté) et `⊘` (rustc échoue aussi) ne comptent pas. Un test qui change de verdict au second
passage est noté instable et ne compte pas. Un niveau qui échoue est rejoué une fois, depuis zéro pour ftlr : s'il passe alors, il est
noté 🎲. C'est une faute de ftlr, groupée avec les autres : elle ne compte pas comme réussie, mais n'est pas une
régression. Les temps et la mémoire sont indicatifs : machine partagée, un seul passage.

`report` compare à [expected.json](expected.json) et sort avec le code 1 sur une **régression** (un niveau attendu réussi qui échoue).
`--complete` échoue aussi s'il manque des projets. Les progrès s'enregistrent par :

    tools/ecosystem.py accept target/ecosystem

Un recul n'est enregistré qu'avec `--allow-worse "raison"`, écrite dans `expected.json`.

## Rejouer un échec

Le rapport groupe les échecs par première erreur : corriger d'abord le groupe qui touche le plus de projets. Pour chaque échec,
`results/NOM.json` donne `error`, `excerpt`, `log` (journal complet dans `logs/`) et `replay`, la commande exacte :

    tools/ecosystem.py run NOM --keep --work /tmp/w
    cd /tmp/w/NOM/src && CARGO_HOME=../../cargo-home CARGO_TARGET_DIR=../target FTLR_HOME=../ftlr-home \
      CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 cargo ftlr test ...

## Ajouter un projet

Une entrée dans [projects.toml](projects.toml) :

- `name`, `repo`, `rev` (SHA complet, l'étiquette en commentaire), `size` (`small`, `medium`, `large`, pour répartir les lots) ;
- au besoin `packages`, `features`, `no_default_features`, `targets` (par défaut `["--tests"]`), `env`, `timeout`, `submodules` ;
- `skip = [{ test = "motif", reason = "pourquoi" }]` : réseau, heure, droits de root, trybuild. Jamais parce que ftlr échoue ;
- `smoke` : `{ bin = "x", runs = [["--version"]] }`, ou `{ file = "x.rs", runs = [[]] }` pour une bibliothèque (le fichier de `smoke/`
  devient un exemple du paquet ; `package` et `dir` désignent un membre d'un workspace) ;
- `edit = { file = "...", after = "signature", insert = "..." }` : la ligne est ajoutée au début du corps qui suit le repère, unique
  dans le fichier. Par défaut `eprintln!("eco-edit");` ; dans une crate `no_std`, mettre
  `insert = "let _ = core::hint::black_box(0xec0u32);"`.

Si le dépôt n'a pas de `Cargo.lock`, en figer un dans `locks/NOM.lock` (`cargo generate-lockfile`). Puis `run NOM` : aucun niveau ne doit
être `⊘`, et `accept` enregistre son état.

## Sécurité

Ce banc exécute du code de tiers. Les projets ne reçoivent qu'une liste courte de variables d'environnement, jamais un secret, et leur `HOME`,
leur cache Cargo et leurs fichiers temporaires sont dans `--work`. **Ce n'est pas un bac à sable** : le code peut lire et écrire tout ce que
l'utilisateur peut. Le job qui le lance ne doit donc avoir ni secret, ni jeton en écriture.

Tests du banc lui-même, sans réseau : `python3 -m unittest discover tools/ecosystem`.
