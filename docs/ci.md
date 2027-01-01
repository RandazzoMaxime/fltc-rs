# Les contrôles

Tout tourne sur les machines gratuites de GitHub. Chaque contrôle se lance aussi chez soi, avec la même commande.

| Workflow | Quand | Ce qu'il dit |
|---|---|---|
| `CI` | chaque PR, `main` | format, clippy, essais sous Linux ; programmes lancés sur un vrai Windows ; avancée du portage vers Mac et Windows |
| `Speed` | PR qui touche au compilateur | la vitesse contre celle de la base, en alternance sur la même machine |
| `Ecosystem` | à la main, la nuit, ou étiquette `ecosystem` sur une PR | le **score** : de vrais projets open source, construits et testés avec rustc et avec ftlr |
| `Nightly` | chaque nuit | `Ecosystem`, et des changements au hasard ; un échec ouvre ou complète une issue `nuit` |
| `Release` | étiquette `v1.2.3`, ou à la main pour répéter | tout ce qui précède, puis le paquet, son installation sur trois systèmes, et un brouillon de release |

## Les systèmes

ftlr tourne sous Linux x86-64. Ailleurs, voici ce qui est vérifié.

- **Windows, les programmes produits.** Construits sous Linux, ils sont lancés sur un vrai Windows et comparés à ceux de rustc, y compris ceux que la
  reprise a modifiés sur place. `tools/ci/windows.py`.
- **Windows et Mac, ftlr lui-même.** Il n'y tourne pas encore. `tools/ci/port.py` compile, lie et teste chaque crate sur place, et dit ce qui l'arrête.
  Ce qui marche est noté dans `tools/ci/port.json` : moins bien échoue, mieux s'y ajoute.

### Programmes `-msvc`

Ils demandent les bibliothèques de Microsoft, que `cargo xwin` télécharge sous la licence de Microsoft. Ce contrôle reste éteint tant que le
propriétaire du dépôt ne l'a pas acceptée pour la CI : *Settings → Secrets and variables → Actions → Variables*, créer `MICROSOFT_LICENSE` avec la
valeur `accepted`. Les bibliothèques ne sont ni gardées en cache ni publiées.

## Se mesurer

    python3 tools/ecosystem.py list
    python3 tools/ecosystem.py run ripgrep --out results      # un projet
    python3 tools/ecosystem.py report results                 # le score, et les échecs groupés par cause

Détail : [tools/ecosystem/README.md](../tools/ecosystem/README.md). Le score de référence est dans `tools/ecosystem/expected.json` ; il ne peut que monter.

    tools/ci/project.sh /tmp/project
    python3 tools/ci/speed.py /tmp/project ANCIEN NOUVEAU     # deux dossiers avec cargo-ftlr et ftlr

Deux passages du même compilateur varient déjà de 10 à 15 % sur une machine partagée : l'alerte est à 25 %.

## Publier une version

1. Une PR change `version` dans `Cargo.toml` et `Cargo.lock`. La fusionner.
2. Répéter : *Actions → Release → Run workflow*. Tout tourne, sauf la publication.
3. `git tag v1.2.3 && git push origin v1.2.3` sur le commit de `main`.
4. Quand tout est vert, relire le brouillon de release et le publier.

Le paquet est optimisé avec un profil de son propre travail et porte ses licences, son empreinte SHA-256 et une attestation de provenance :
`gh attestation verify FICHIER --repo PROPRIÉTAIRE/DÉPÔT`.

## Réglages du dépôt

À faire une fois, par le propriétaire :

- *Settings → Rules* : sur `main`, exiger une PR et le contrôle `all` ; sur les étiquettes `v*`, réserver leur création.
- *Settings → Environments → release* : se mettre en relecteur, pour que rien ne parte sans un accord.
- *Settings → Actions → General* : demander un accord avant de lancer les workflows de contributeurs extérieurs.
- Ne jamais brancher une machine personnelle comme runner : une PR pourrait y lancer son code.
