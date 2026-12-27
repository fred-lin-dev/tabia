# Tabia

Un répertoire d'ouvertures avec répétition espacée (FSRS), sur PC et téléphone,
sans limite de coups. Les données restent sur ton PC.

## Lancer

Il faut Rust, Node 22 ou plus récent, et un compilateur C (pour SQLite).

```bash
cd web && npm ci && npm run build && cd ..
cargo run --release
```

Puis ouvre <http://127.0.0.1:8787>. L'interface est incluse dans l'exécutable :
après une modification dans `web/`, relance les deux commandes.

## Sur le téléphone

Installe [Tailscale](https://tailscale.com) sur le PC et le téléphone, avec le
même compte, puis sur le PC :

```bash
tailscale serve --bg 8787
```

La commande affiche une adresse en `https://…ts.net`. Ouvre-la sur le
téléphone et choisis « Ajouter à l'écran d'accueil ». Le PC doit être allumé.

Tabia n'a pas de mot de passe. `--host 0.0.0.0` l'ouvre à tout le réseau
local : à éviter hors de chez toi.

## Fonctionnement

- Une carte est une position où c'est à toi de jouer. Deux ordres de coups qui
  mènent à la même position partagent la même carte.
- Une erreur est notée « À revoir », et la position revient dans la séance.
- La journée commence à 4 h, comme dans Anki.
- Supprimer un coup supprime aussi la suite, sauf ce qu'une autre ligne atteint.
- Clavier : `Entrée` ou `Espace` pour Bien, `1` `2` `3` pour Difficile, Bien,
  Facile, et les flèches dans le répertoire.

## Données

Tout est dans `~/.local/share/tabia/tabia.db`, avec une copie par jour dans
`sauvegardes/` (les 14 dernières). Ces copies sont sur le même disque : exporte
aussi ton répertoire en PGN de temps en temps.

## Développement

`cargo run` puis, dans `web/`, `npm run dev`. Tests : `cargo test`.

| Fichier | Rôle |
|---|---|
| `src/chess.rs` | clés de position, coups légaux |
| `src/pgn.rs` | import et export PGN |
| `src/store.rs` | SQLite, graphe du répertoire, planification |
| `src/api.rs` | API HTTP |
| `web/src/` | interface (chessground) |

## Suite prévue

1. Trous du répertoire : réponses adverses fréquentes non préparées.
2. Stockfish et parties de maîtres pour choisir un coup.
3. Import de tes parties pour voir où tu sors du répertoire.

Licence GPL-3.0-or-later, comme shakmaty et chessground.
