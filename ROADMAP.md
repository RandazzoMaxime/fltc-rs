# Roadmap

Le cap : être le compilateur de tous les jours, et laisser rustc construire ce qui est livré.

Les chiffres visés sont des cibles, pas des promesses. « Aujourd'hui » renvoie aux mesures du [README](README.md), sur une app de bureau de
999 crates.

## Étapes, dans l'ordre

### 1. Confiance

- [ ] Essayer sur un vrai Windows : app complète, paniques à travers du C++, `.exe` encore ouvert pendant un build.
- [x] Construire chaque nuit une cinquantaine de projets open source connus, lancer leurs tests, et comparer à rustc : 230 niveaux sur 250 au
  01.01.2027 ([docs/ci.md](docs/ci.md)).

**Fini quand** 95 % de ces projets passent et que chaque échec a son ticket.

### 2. Plus de cas lent courant

- [ ] `derive` ajouté, et type neuf qui en porte un (20 à 40 s aujourd'hui).
- [ ] Variante retirée ou changée, valeur d'un `static`, struct n-uplet.
- [ ] `impl` d'un trait dont les méthodes sont appelées partout : `Display`, `Clone`, `Default`.

**Fini quand** 95 % des modifications réelles prennent moins de 3 s, pour Linux et pour Windows.

### 3. Débogage

- [ ] Numéros de ligne dans les traces et les profileurs.
- [ ] Variables dans le débogueur.
- [ ] Noms des fonctions dans les traces `-msvc`.

**Fini quand** un point d'arrêt posé dans l'éditeur s'arrête au bon endroit.

### 4. Un `check` digne de confiance

- [ ] Attraper plus d'erreurs, famille par famille, mesuré sur les tests de rustc.
- [ ] Le brancher dans les éditeurs.

**Fini quand** 85 % des programmes faux sont refusés (62 % aujourd'hui), toujours presque sans faux refus.

### 5. Plus léger

- [ ] Image de reprise de 2 à 3 Go (4,7 Go aujourd'hui), par exemple sans le texte ni les arbres des crates de crates.io.
- [ ] Moins de mémoire au premier build (6,5 Go aujourd'hui).

**Fini quand** une grande app se construit sur un portable de 16 Go sans y penser.

### 6. À froid

- [ ] Typer et générer le code sur plusieurs fils. C'est un pari : cela touche au cœur du compilateur.

**Fini quand** un build à froid prend moins de 60 s (93 à 104 s aujourd'hui).

### 7. Autres machines

- [ ] Mac Apple Silicon. C'est l'autre pari : il faut un générateur de code ARM entier.
- [ ] Lancer ftlr directement sous Windows. Les obstacles sont listés dans [docs/windows.md](docs/windows.md#running-ftlr-on-windows).

**Fini quand** les mêmes tests passent sur chaque plateforme.

## Pourquoi cet ordre

- Un compilateur rapide qui se trompe une fois est abandonné : la confiance passe avant la vitesse.
- Sans numéros de ligne, on revient à rustc au premier bug difficile. Un build à froid, lui, est rare.

## En continu

- **Documentation** : corriger [docs/README-ftlr.md](docs/README-ftlr.md), qui décrit encore ftlr sans vérification des emprunts ni avertissements.
  Ajouter un README en anglais.
- **Taille des fichiers** : un plafond de lignes que la CI fait respecter. Le plus gros en a 4 300.
- **Vitesse** : une mesure à chaque PR, pour qu'un ralentissement se voie.
- **Lien avec [ftlr](https://github.com/netrondev/ftlr)** : lui proposer les corrections générales.

## Hors du sujet

- Les builds de production : LLVM optimise mieux, et rustc reste la référence.
- Toutes les règles de clippy : les 587 présentes suffisent, d'autres s'ajoutent quand elles manquent à l'usage.
