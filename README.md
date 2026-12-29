# Tabia

Un répertoire d'ouvertures avec répétition espacée (FSRS), sans serveur et sans
limite de coups. L'application s'installe depuis le navigateur, sur PC et
téléphone, et fonctionne hors connexion.

## Publier

1. Dans ce dépôt : **Settings → Pages → Source : GitHub Actions**.
2. Chaque envoi sur `main` teste, compile et publie l'application. Les appareils
   se mettent à jour seuls à l'ouverture, jamais pendant une révision.

## Synchroniser plusieurs appareils

La progression passe par un second dépôt, **privé**, par exemple
`tabia-donnees`. Dans l'application : **Réviser → Synchroniser mes appareils**,
puis suis les étapes.

- La clé GitHub ne doit donner accès qu'à ce dépôt, avec la permission
  « Contents : Read and write ». Elle reste dans le navigateur de l'appareil.
- Toutes les pages d'un même compte GitHub Pages partagent le stockage du
  navigateur : n'y publie pas d'application en qui tu n'as pas confiance.
- Sur iPhone, ajoute d'abord Tabia à l'écran d'accueil, puis colle la clé dans
  l'application installée : son stockage est séparé de celui de Safari.

## Trous du répertoire

L'onglet **Trous** cherche les réponses adverses fréquentes que tu n'as pas
préparées, d'après les parties Lichess de ton niveau. Il faut un compte
Lichess ; la connexion ne demande aucune permission.

Tabia multiplie les fréquences le long de ton répertoire pour estimer la part
de tes parties qui arrivent à chaque position. Une réponse qui rejoint une
position déjà préparée n'est pas un trou. Les statistiques sont gardées 90 jours
sur l'appareil et ne sont pas synchronisées.

Les **lignes à terminer** sont celles que tu as enregistrées jusqu'à un coup
adverse, sans ta réponse. Elles sont listées même rares, et sans connexion.

## Clavier

Dans le répertoire, ← et → parcourent la ligne. Quand plusieurs coups sont
enregistrés, → ouvre le choix : ↑ et ↓ pour changer, → ou Entrée pour jouer,
Échap pour annuler.

## Trou suivant

Dans le répertoire, **Trou suivant** mène au trou le plus fréquent de la branche
ouverte, puis remonte vers les branches voisines. Il suit les réglages de la
page Trous.

Une étiquette **Rare** apparaît quand la ligne ouverte passe sous la fréquence
choisie dans la page Trous, avec le coup qui l'a fait passer dessous.

## Stockfish

Dans le répertoire, le bouton **Stockfish** affiche les trois meilleurs coups de
la position. Il tourne sur l'appareil, même hors connexion. C'est la version
légère de [Stockfish.js](https://github.com/nmrugg/stockfish.js), reprise dans
`web/public/stockfish-19.0.2/`. L'évaluation est du point de vue des Blancs.

## Fonctionnement

- Une carte est une position où c'est à toi de jouer. Deux ordres de coups qui
  mènent à la même position partagent la même carte, et la révision tire au sort
  celui qui est joué.
- **Par lignes**, tu joues tes coups à la suite et l'adversaire répond. **Par
  positions**, chaque position est posée seule. Le planning est le même.
- Une position nouvelle ou ratée doit être réussie deux fois dans la séance.
  La première réponse fixe la prochaine date ; une faute la ramène à demain.
- Un coup déjà réussi deux fois dans la séance se joue tout seul.
- **L’entraînement libre** répète en boucle tout ce qui suit une position, sans limite de nouvelles positions. Les réponses comptent comme en révision. Un tour interrompu reprend où il en était, sur le même appareil.
- La journée commence à 4 h, comme dans Anki.
- Supprimer un coup supprime aussi la suite, sauf ce qu'une autre ligne atteint.

## Données

L'appareil (IndexedDB) et le dépôt de synchro gardent les mêmes fichiers :

- `repertoire.json` : coups et notes, datés. Le plus récent gagne, et une
  suppression reste écrite pour ne pas être annulée par un autre appareil.
- `revisions/AAAA-MM.json` : journal des réponses. Les cartes sont recalculées
  en le rejouant, donc deux appareils utilisés hors connexion se rejoignent.

Sans synchro, effacer les données du navigateur efface tout : pense à exporter
ton répertoire en PGN. Cet export ne contient pas les révisions.

## Développement

Il faut Rust, Node 22 ou plus récent, et :

```bash
rustup target add wasm32-unknown-unknown
```

```bash
cargo install wasm-bindgen-cli --version 0.2.131 --locked
```

Puis, dans `web/` : `npm ci` et `npm run dev`. Tests du cœur : `cargo test`.

| Fichier | Rôle |
|---|---|
| `src/chess.rs` | clés de position, coups légaux |
| `src/pgn.rs` | import et export PGN |
| `src/core.rs` | état, planification, fusion |
| `src/lib.rs` | lien WebAssembly |
| `web/src/sync.ts` | échanges avec GitHub |
| `web/src/engine.ts` | dialogue avec Stockfish |
| `web/src/lichess.ts` | connexion et statistiques Lichess |
| `web/src/` | interface (chessground) |

## Suite prévue

1. Import de tes parties pour voir où tu sors du répertoire.

Licence GPL-3.0-or-later, comme shakmaty et chessground.
