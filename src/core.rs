//! État de l'application, en mémoire : coups, notes et journal des réponses.
//!
//! Tout est conçu pour fusionner deux appareils utilisés chacun de leur côté :
//! - un coup ou une note porte une date, et la plus récente gagne. Une
//!   suppression reste écrite, sinon l'autre appareil ferait revenir le coup ;
//! - les réponses forment un journal en ajout seul, réuni par identifiant. Les
//!   cartes FSRS ne sont jamais enregistrées : on les recalcule en le rejouant.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use rs_fsrs::{Card, FSRS, Parameters, Rating, Seed};
use serde::{Deserialize, Serialize};
use shakmaty::{Chess, Position};

use crate::{
    chess::{self, Played, Side},
    pgn,
};

const FORMAT: u32 = 1;
const REPERTOIRE: &str = "repertoire.json";
const DEFAULT_NEW_PER_DAY: usize = 20;

/// L'instant présent et les bornes de la journée locale, fournis par le navigateur.
#[derive(Clone, Copy, Deserialize)]
pub struct Clock {
    pub now: i64,
    pub day_start: i64,
    pub day_end: i64,
}

#[derive(Clone, Debug)]
pub struct Edge {
    pub uci: String,
    pub san: String,
    pub to_key: String,
}

/// Répertoire d'une couleur. C'est un graphe de positions, pas un arbre :
/// les transpositions se rejoignent d'elles-mêmes.
#[derive(Default)]
pub struct Graph(HashMap<String, Vec<Edge>>);

impl Graph {
    pub fn moves(&self, key: &str) -> &[Edge] {
        self.0.get(key).map_or(&[], Vec::as_slice)
    }

    fn reachable(&self, from: &str) -> HashSet<String> {
        let mut seen = HashSet::from([from.to_string()]);
        let mut todo = vec![from];
        while let Some(k) = todo.pop() {
            for e in self.moves(k) {
                if seen.insert(e.to_key.clone()) {
                    todo.push(&e.to_key);
                }
            }
        }
        seen
    }

    /// Positions dans l'ordre des lignes, pour apprendre une variante d'un bloc.
    fn line_order(&self, from: &str) -> Vec<String> {
        let (mut seen, mut out, mut todo) = (HashSet::new(), Vec::new(), vec![from.to_string()]);
        while let Some(k) = todo.pop() {
            if seen.insert(k.clone()) {
                todo.extend(self.moves(&k).iter().rev().map(|e| e.to_key.clone()));
                out.push(k);
            }
        }
        out
    }

    /// Pour chaque position, le coup qui y mène par le chemin le plus court.
    fn parents(&self) -> HashMap<&str, (&str, &Edge)> {
        self.parents_from(&chess::start_key())
    }

    fn parents_from(&self, start: &str) -> HashMap<&str, (&str, &Edge)> {
        let mut out = HashMap::new();
        let Some((start, _)) = self.0.get_key_value(start) else { return out };
        let mut todo = VecDeque::from([start.as_str()]);
        while let Some(k) = todo.pop_front() {
            for e in self.moves(k) {
                if e.to_key != *start && !out.contains_key(e.to_key.as_str()) {
                    out.insert(e.to_key.as_str(), (k, e));
                    todo.push_back(&e.to_key);
                }
            }
        }
        out
    }

    /// Pour chaque position, tous les coups qui y mènent.
    fn incoming(&self) -> HashMap<&str, Vec<(&str, &Edge)>> {
        let mut out: HashMap<&str, Vec<_>> = HashMap::new();
        for (from, edges) in &self.0 {
            for e in edges {
                out.entry(&e.to_key).or_default().push((from.as_str(), e));
            }
        }
        // L'ordre d'une HashMap change à chaque lancement : on le fixe.
        out.values_mut().for_each(|v| v.sort_by(|a, b| (a.0, &a.1.uci).cmp(&(b.0, &b.1.uci))));
        out
    }

    /// Suite d'une ligne depuis `k`, en passant par le plus possible de
    /// positions de `left`, qui en sont retirées. S'arrête après la dernière.
    fn extend<'a>(
        &'a self,
        mut k: &'a str,
        side: Side,
        seen: &mut HashSet<&'a str>,
        left: &mut HashSet<String>,
    ) -> Vec<(&'a str, &'a Edge)> {
        let mut out = Vec::new();
        loop {
            let target = chess::turn_of(k) == side && left.remove(k);
            let below = |e: &Edge| self.reachable(&e.to_key).intersection(left).count();
            let best = self
                .moves(k)
                .iter()
                .filter(|e| !seen.contains(e.to_key.as_str()))
                .rev() // à égalité, `max_by_key` garde le dernier : on veut le premier
                .map(|e| (below(e), e))
                .max_by_key(|(n, _)| *n);
            match best {
                Some((n, e)) if n > 0 => {
                    out.push((k, e));
                    seen.insert(&e.to_key);
                    k = &e.to_key;
                }
                _ => {
                    // La ligne finit sur ton coup.
                    out.extend(self.moves(k).first().filter(|_| target).map(|e| (k, e)));
                    return out;
                }
            }
        }
    }

    fn edge_ids(&self, side: Side) -> impl Iterator<Item = (Side, String, String)> {
        self.0.iter().flat_map(move |(k, v)| v.iter().map(move |e| (side, k.clone(), e.uci.clone())))
    }

    fn own_positions(&self, side: Side) -> impl Iterator<Item = &String> {
        self.0.keys().filter(move |k| chess::turn_of(k) == side)
    }
}

#[derive(Serialize)]
pub struct Node {
    pub uci: String,
    pub san: String,
    pub key: String,
    pub saved: bool,
}

#[derive(Serialize)]
pub struct Choice {
    pub uci: String,
    pub san: String,
    /// Nombre de tes positions à réviser au-delà de ce coup.
    pub cards: usize,
}

#[derive(Serialize)]
pub struct LineView {
    pub nodes: Vec<Node>,
    pub key: String,
    pub turn: Side,
    pub check: bool,
    pub dests: BTreeMap<String, Vec<String>>,
    pub moves: Vec<Choice>,
    pub note: String,
    /// Date en millisecondes, comme toutes celles échangées avec l'interface.
    pub due: Option<i64>,
    /// Le dernier coup est nouveau mais rejoint une position enregistrée :
    /// la ligne déjà connue qui y mène, en (coup, notation).
    pub transposes: Option<Vec<(String, String)>>,
}

#[derive(Serialize)]
pub struct Answer {
    pub uci: String,
    pub san: String,
    pub key: String,
}

/// Façon de s'entraîner.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Les coups s'enchaînent depuis le début, comme dans une partie.
    Lines,
    /// Une position à la fois.
    Positions,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    New,
    Due,
    /// Déjà apprise et pas encore à revoir.
    Known,
    /// Pas encore apprise, et hors de la limite du jour.
    Locked,
}

#[derive(Serialize)]
pub struct TrainCard {
    pub kind: Kind,
    pub check: bool,
    pub dests: BTreeMap<String, Vec<String>>,
    pub answers: Vec<Answer>,
    pub version: i64,
    pub note: String,
}

#[derive(Serialize, Clone)]
pub struct TrainStep {
    pub key: String,
    pub uci: String,
    pub san: String,
    pub to_key: String,
}

#[derive(Serialize)]
pub struct TrainLine {
    pub side: Side,
    /// Rien n'est demandé avant ce demi-coup.
    pub from: usize,
    pub steps: Vec<TrainStep>,
}

#[derive(Serialize)]
pub struct Training {
    pub lines: Vec<TrainLine>,
    /// Par position. Une clé dit qui a le trait, donc de quel répertoire il s'agit.
    pub cards: HashMap<String, TrainCard>,
}

#[derive(Serialize)]
pub struct SideStats {
    pub side: Side,
    pub positions: usize,
    pub learned: usize,
    pub due: usize,
    pub new_today: usize,
}

#[derive(Serialize)]
pub struct Stats {
    pub sides: Vec<SideStats>,
    pub reviewed_today: usize,
    /// Part de réponses justes sur 30 jours, hors premières fois.
    pub retention: Option<f64>,
    pub next_due: Option<i64>,
    pub new_per_day: usize,
}

#[derive(Serialize)]
pub struct ImportReport {
    pub added: usize,
    pub known: usize,
    pub games: usize,
    pub skipped_games: usize,
    pub errors: usize,
    pub truncated: usize,
    /// Positions où plusieurs de tes coups sont enregistrés.
    pub ambiguous: usize,
}

#[derive(Deserialize)]
pub struct Answered {
    pub id: String,
    pub side: Side,
    pub key: String,
    pub rating: u8,
    pub played: String,
    pub version: i64,
}

/// Réponse fréquente sans suite préparée.
#[derive(Serialize)]
pub struct Gap {
    /// Position à laquelle il faut répondre.
    pub key: String,
    pub path: Vec<String>,
    pub line: Vec<String>,
    /// Part de tes parties qui passent par là, si tu suis ton répertoire.
    pub chance: f64,
    /// Ligne enregistrée qui s'arrête sur un coup adverse.
    pub unfinished: bool,
    #[serde(skip)]
    best: f64,
}

#[derive(Serialize)]
pub struct Gaps {
    pub gaps: Vec<Gap>,
    /// Autres lignes à terminer : rares, ou de fréquence inconnue (0).
    pub unfinished: Vec<Gap>,
    /// Prochaine position dont il faut demander les statistiques.
    pub next: Option<String>,
    pub explored: usize,
    /// Positions sans statistiques, avec la part de tes parties qui y passent.
    #[serde(skip)]
    unknown: HashMap<String, f64>,
    /// Part de tes parties qui passent par chaque position, trous compris.
    #[serde(skip)]
    odds: HashMap<String, f64>,
}

/// À quelle fréquence tu arriveras au bout d'une ligne.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Odds {
    /// Il faut d'abord les statistiques de cette position.
    Need(String),
    /// Trop peu de parties pour le dire.
    Unknown,
    /// `crossed` : le coup qui fait passer sous le seuil, si la ligne y est.
    /// Au-delà, `chance` peut n'être qu'un maximum : `at_most`.
    Known { chance: f64, at_most: bool, crossed: Option<usize> },
}

/// Où aller ensuite, depuis une ligne du répertoire.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum NextGap {
    Found { path: Vec<String>, key: String, chance: f64, unfinished: bool },
    /// Il faut d'abord les statistiques de cette position.
    Need(String),
    Nothing,
}

/// Statistiques d'une position : total des parties, puis (coup, parties).
#[derive(Deserialize)]
pub struct PositionStats {
    pub key: String,
    pub total: u64,
    pub moves: Vec<(String, u64)>,
}

struct Reply {
    uci: String,
    san: String,
    to_key: String,
    share: f64,
}

/// En dessous, les pourcentages ne veulent plus rien dire.
const MIN_GAMES: u64 = 50;

type PosId = (Side, String);

struct MoveRec {
    at: i64,
    alive: bool,
    san: String,
    to_key: String,
}

/// Réponse du journal. La note 0 marque une remise à zéro de la carte.
#[derive(Clone, PartialEq)]
struct Review {
    side: Side,
    key: String,
    at: i64,
    rating: u8,
    played: String,
}

/// Résultat du journal rejoué.
#[derive(Default)]
struct Replay {
    cards: HashMap<PosId, Card>,
    /// (date, première fois, juste) pour chaque réponse.
    answers: Vec<(i64, bool, bool)>,
}

#[derive(Serialize, Deserialize)]
struct RepertoireFile {
    format: u32,
    new_per_day: (i64, usize),
    /// (couleur, position, coup, date, présent)
    moves: Vec<(Side, String, String, i64, bool)>,
    /// (couleur, position, date, texte)
    notes: Vec<(Side, String, i64, String)>,
}

#[derive(Serialize, Deserialize)]
struct ReviewFile {
    format: u32,
    /// (identifiant, couleur, position, date, note, coup joué)
    reviews: Vec<(String, Side, String, i64, u8, String)>,
}

#[derive(Serialize)]
pub struct File {
    pub path: String,
    pub text: String,
}

pub struct Core {
    moves: HashMap<(Side, String, String), MoveRec>,
    notes: HashMap<PosId, (i64, String)>,
    new_per_day: (i64, usize),
    reviews: HashMap<String, Review>,
    replay: Replay,
    last_at: i64,
    dirty: BTreeSet<String>,
    /// Réponses jouées par position, d'après Lichess. Ni enregistré ni synchronisé ici.
    replies: HashMap<String, Vec<Reply>>,
}

impl Default for Core {
    fn default() -> Self {
        Self {
            moves: HashMap::new(),
            notes: HashMap::new(),
            new_per_day: (0, DEFAULT_NEW_PER_DAY),
            reviews: HashMap::new(),
            replay: Replay::default(),
            last_at: 0,
            dirty: BTreeSet::new(),
            replies: HashMap::new(),
        }
    }
}

impl Core {
    /// Date strictement croissante : garde l'ordre des coups d'un import, et
    /// passe après tout ce qu'on a vu, même si l'horloge d'un appareil avance.
    fn tick(&mut self, now: i64) -> i64 {
        self.last_at = now.max(self.last_at + 1);
        self.last_at
    }

    fn graph(&self, side: Side) -> Graph {
        let mut edges: Vec<_> =
            self.moves.iter().filter(|((s, ..), m)| *s == side && m.alive).collect();
        edges.sort_by(|(ka, a), (kb, b)| (a.at, ka).cmp(&(b.at, kb)));
        let mut g = Graph::default();
        for ((_, from, uci), m) in edges {
            let e = Edge { uci: uci.clone(), san: m.san.clone(), to_key: m.to_key.clone() };
            g.0.entry(from.clone()).or_default().push(e);
        }
        // Après une fusion, une suite peut avoir perdu le coup qui y menait.
        let alive = g.reachable(&chess::start_key());
        g.0.retain(|k, _| alive.contains(k));
        g
    }

    fn note(&self, side: Side, key: &str) -> String {
        self.notes.get(&(side, key.to_string())).map_or(String::new(), |n| n.1.clone())
    }

    fn card(&self, side: Side, key: &str) -> Option<&Card> {
        self.replay.cards.get(&(side, key.to_string()))
    }

    // ---- Répertoire

    pub fn line(&self, side: Side, moves: &[String]) -> Result<LineView> {
        let graph = self.graph(side);
        let (pos, played) = replay_line(moves)?;
        let nodes: Vec<Node> = played
            .into_iter()
            .map(|p| Node {
                saved: graph.moves(&p.from_key).iter().any(|e| e.uci == p.uci),
                uci: p.uci,
                san: p.san,
                key: p.to_key,
            })
            .collect();
        let key = chess::key(&pos);
        let moves: Vec<Choice> = graph
            .moves(&key)
            .iter()
            .map(|e| Choice {
                uci: e.uci.clone(),
                san: e.san.clone(),
                cards: graph
                    .reachable(&e.to_key)
                    .iter()
                    .filter(|k| chess::turn_of(k) == side && !graph.moves(k).is_empty())
                    .count(),
            })
            .collect();
        let parents = graph.parents();
        let transposes = nodes
            .last()
            .filter(|n| !n.saved && parents.contains_key(key.as_str()))
            .map(|_| shortest_path(&key, &parents));
        let due = self
            .card(side, &key)
            .filter(|_| !moves.is_empty())
            .map(|c| c.due.timestamp_millis());
        Ok(LineView {
            nodes,
            turn: pos.turn().into(),
            check: pos.is_check(),
            dests: chess::dests(&pos),
            moves,
            note: self.note(side, &key),
            due,
            transposes,
            key,
        })
    }

    fn insert(&mut self, side: Side, moves: Vec<Played>, now: i64) -> usize {
        let mut added = 0;
        for m in moves {
            let id = (side, m.from_key, m.uci);
            if self.moves.get(&id).is_some_and(|r| r.alive) {
                continue;
            }
            let at = self.tick(now);
            self.moves.insert(id, MoveRec { at, alive: true, san: m.san, to_key: m.to_key });
            added += 1;
        }
        if added > 0 {
            self.dirty.insert(REPERTOIRE.into());
        }
        added
    }

    pub fn add_line(&mut self, side: Side, moves: &[String], now: i64) -> Result<usize> {
        let (_, played) = replay_line(moves)?;
        Ok(self.insert(side, played, now))
    }

    /// Coups qui disparaissent avec celui-ci : lui, et tout ce qui n'est plus
    /// atteignable sans lui.
    fn doomed(&self, side: Side, key: &str, uci: &str) -> Vec<(Side, String, String)> {
        let mut graph = self.graph(side);
        let before: HashSet<_> = graph.edge_ids(side).collect();
        if let Some(v) = graph.0.get_mut(key) {
            v.retain(|e| e.uci != uci);
        }
        let alive = graph.reachable(&chess::start_key());
        graph.0.retain(|k, _| alive.contains(k));
        let after: HashSet<_> = graph.edge_ids(side).collect();
        before.difference(&after).cloned().collect()
    }

    pub fn count_delete(&self, side: Side, key: &str, uci: &str) -> usize {
        self.doomed(side, key, uci).len()
    }

    pub fn delete_move(&mut self, side: Side, key: &str, uci: &str, id: String, now: i64) -> usize {
        let doomed = self.doomed(side, key, uci);
        if doomed.is_empty() {
            return 0;
        }
        let at = self.tick(now);
        for d in &doomed {
            if let Some(m) = self.moves.get_mut(d) {
                (m.at, m.alive) = (at, false);
            }
        }
        self.dirty.insert(REPERTOIRE.into());
        if self.card(side, key).is_some() {
            // La bonne réponse a changé : la carte repart de zéro.
            let r = Review { side, key: key.into(), at, rating: 0, played: uci.into() };
            self.log(id, r);
        }
        doomed.len()
    }

    pub fn set_note(&mut self, side: Side, key: &str, text: &str, now: i64) -> Result<()> {
        chess::from_key(key)?;
        let text = text.trim();
        if self.note(side, key) != text {
            let at = self.tick(now);
            self.notes.insert((side, key.into()), (at, text.into()));
            self.dirty.insert(REPERTOIRE.into());
        }
        Ok(())
    }

    pub fn import(&mut self, side: Side, text: &str, max_ply: usize, now: i64) -> Result<ImportReport> {
        let parsed = pgn::parse(text, max_ply)?;
        let total = parsed.moves.len();
        let added = self.insert(side, parsed.moves, now);
        for (key, text) in &parsed.notes {
            let old = self.note(side, key);
            if old.is_empty() {
                self.set_note(side, key, text, now)?;
            } else if !old.contains(text.as_str()) {
                self.set_note(side, key, &format!("{old}\n{text}"), now)?;
            }
        }
        let graph = self.graph(side);
        Ok(ImportReport {
            added,
            known: total - added,
            games: parsed.games,
            skipped_games: parsed.skipped_games,
            errors: parsed.errors,
            truncated: parsed.truncated,
            ambiguous: graph.own_positions(side).filter(|k| graph.moves(k).len() > 1).count(),
        })
    }

    pub fn export(&self, side: Side) -> String {
        let title = match side {
            Side::White => "Répertoire blanc",
            Side::Black => "Répertoire noir",
        };
        let notes = self
            .notes
            .iter()
            .filter(|((s, _), (_, text))| *s == side && !text.is_empty())
            .map(|((_, k), (_, text))| (k.clone(), text.clone()))
            .collect();
        pgn::export(&self.graph(side), &notes, title)
    }

    pub fn set_new_per_day(&mut self, n: usize, now: i64) {
        self.new_per_day = (self.tick(now), n.min(9999));
        self.dirty.insert(REPERTOIRE.into());
    }

    // ---- Révision

    fn new_left(&self, c: Clock) -> usize {
        let done = self.replay.answers.iter().filter(|(at, new, _)| *new && *at >= c.day_start).count();
        self.new_per_day.1.saturating_sub(done)
    }

    /// Séance du jour : à revoir d'abord, puis les nouvelles dans la limite.
    pub fn review(&self, sides: &[Side], mode: Mode, clock: Clock) -> Result<Training> {
        let mut new_left = self.new_left(clock);
        let (mut due, mut fresh) = (Vec::new(), Vec::new());
        for &side in sides {
            let graph = self.graph(side);
            for key in graph.line_order(&chess::start_key()) {
                if chess::turn_of(&key) != side || graph.moves(&key).is_empty() {
                    continue;
                }
                match self.card(side, &key) {
                    Some(c) if c.due.timestamp_millis() < clock.day_end => due.push((c.due, side, key)),
                    None if new_left > 0 => {
                        new_left -= 1;
                        fresh.push((side, key));
                    }
                    _ => {}
                }
            }
        }
        due.sort_by_key(|(d, ..)| *d);
        let targets: Vec<_> = due.into_iter().map(|(_, s, k)| (s, k)).chain(fresh).collect();
        let mut out = Training { lines: Vec::new(), cards: HashMap::new() };
        // On garde l'ordre des échéances, même si les deux couleurs se mélangent.
        let graphs: HashMap<Side, Graph> = sides.iter().map(|&s| (s, self.graph(s))).collect();
        let mut left: HashMap<Side, HashSet<String>> = HashMap::new();
        for (side, key) in &targets {
            left.entry(*side).or_default().insert(key.clone());
        }
        let all = left.clone();
        for (side, key) in &targets {
            let (graph, left) = (&graphs[side], left.entry(*side).or_default());
            if !left.contains(key) {
                continue;
            }
            let path = random_path(key, &graph.incoming(), &graph.parents(), clock.now);
            self.push_line(&mut out, graph, *side, mode, Vec::new(), path, key, left, |k| all[side].contains(k))?;
        }
        Ok(out)
    }

    /// Entraînement libre sur tout ce qui suit une position, sans planification.
    pub fn drill(&self, side: Side, moves: &[String], mode: Mode, clock: Clock) -> Result<Training> {
        let graph = self.graph(side);
        let (pos, played) = replay_line(moves)?;
        let here = chess::key(&pos);
        let prefix: Vec<TrainStep> = played
            .into_iter()
            .map(|p| TrainStep { key: p.from_key, uci: p.uci, san: p.san, to_key: p.to_key })
            .collect();
        let targets: Vec<String> = graph
            .line_order(&here)
            .into_iter()
            .filter(|k| chess::turn_of(k) == side && !graph.moves(k).is_empty())
            .collect();
        let mut left: HashSet<String> = targets.iter().cloned().collect();
        let parents = graph.parents_from(&here);
        let mut out = Training { lines: Vec::new(), cards: HashMap::new() };
        // Pas de limite de nouvelles positions ici.
        let planned = |k: &str| self.card(side, k).is_none_or(|c| c.due.timestamp_millis() < clock.day_end);
        for key in &targets {
            if left.contains(key) {
                let (path, prefix) = (trace(key, &parents), prefix.clone());
                self.push_line(&mut out, &graph, side, mode, prefix, path, key, &mut left, planned)?;
            }
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn push_line<'a>(
        &self,
        out: &mut Training,
        graph: &'a Graph,
        side: Side,
        mode: Mode,
        mut steps: Vec<TrainStep>,
        mut path: Vec<(&'a str, &'a Edge)>,
        key: &'a str,
        left: &mut HashSet<String>,
        planned: impl Fn(&str) -> bool,
    ) -> Result<()> {
        let mut from = steps.len();
        match mode {
            Mode::Lines => {
                let mut seen: HashSet<&str> = path.iter().map(|(k, _)| *k).chain([key]).collect();
                for (k, _) in &path {
                    left.remove(*k);
                }
                path.extend(graph.extend(key, side, &mut seen, left));
            }
            Mode::Positions => {
                left.remove(key);
                from += path.len();
                path.extend(graph.moves(key).first().map(|e| (key, e)));
            }
        }
        for (k, e) in path {
            if steps.len() >= from && chess::turn_of(k) == side && !out.cards.contains_key(k) {
                let card = self.card(side, k);
                let kind = match (card.is_some(), planned(k)) {
                    (true, true) => Kind::Due,
                    (true, false) => Kind::Known,
                    (false, true) => Kind::New,
                    (false, false) => Kind::Locked,
                };
                let pos = chess::from_key(k)?;
                let answers = graph.moves(k).iter().map(|e| Answer {
                    uci: e.uci.clone(),
                    san: e.san.clone(),
                    key: e.to_key.clone(),
                });
                out.cards.insert(k.to_string(), TrainCard {
                    kind,
                    check: pos.is_check(),
                    dests: chess::dests(&pos),
                    answers: answers.collect(),
                    version: card.map_or(0, version),
                    note: self.note(side, k),
                });
            }
            steps.push(TrainStep {
                key: k.to_string(),
                uci: e.uci.clone(),
                san: e.san.clone(),
                to_key: e.to_key.clone(),
            });
        }
        out.lines.push(TrainLine { side, from, steps });
        Ok(())
    }

    /// Enregistre une réponse. Renvoie la nouvelle version de la carte, ou rien
    /// si elle a changé depuis que la séance l'a chargée (révisée ailleurs, ou
    /// coup supprimé).
    pub fn answer(&mut self, a: Answered, now: i64) -> Result<Option<i64>> {
        ensure!((1..=4).contains(&a.rating), "note inconnue : {}", a.rating);
        let gone = chess::turn_of(&a.key) != a.side || self.graph(a.side).moves(&a.key).is_empty();
        if gone || self.card(a.side, &a.key).map_or(0, version) != a.version {
            return Ok(None);
        }
        let at = self.tick(now);
        let r = Review { side: a.side, key: a.key, at, rating: a.rating, played: a.played };
        let id = (r.side, r.key.clone());
        self.log(a.id, r);
        Ok(self.replay.cards.get(&id).map(version))
    }

    fn log(&mut self, id: String, r: Review) {
        self.dirty.insert(month_file(r.at));
        // `tick` garantit que cette entrée est la dernière : inutile de tout rejouer.
        self.replay.apply(&scheduler(), &r);
        self.reviews.insert(id, r);
    }

    pub fn stats(&self, clock: Clock) -> Stats {
        let mut left = self.new_left(clock);
        let mut next_due: Option<i64> = None;
        let mut sides = Vec::new();
        for side in Side::BOTH {
            let graph = self.graph(side);
            let (mut positions, mut learned, mut due) = (0, 0, 0);
            for k in graph.own_positions(side) {
                positions += 1;
                if let Some(c) = self.card(side, k) {
                    let at = c.due.timestamp_millis();
                    learned += 1;
                    due += usize::from(at < clock.day_end);
                    next_due = Some(next_due.map_or(at, |d| d.min(at)));
                }
            }
            let new_today = left.min(positions - learned);
            left -= new_today;
            sides.push(SideStats { side, positions, learned, due, new_today });
        }
        let month_ago = clock.now - 30 * 86_400_000;
        let seen: Vec<bool> = self
            .replay
            .answers
            .iter()
            .filter(|(at, new, _)| !new && *at >= month_ago)
            .map(|a| a.2)
            .collect();
        Stats {
            sides,
            reviewed_today: self.replay.answers.iter().filter(|a| a.0 >= clock.day_start).count(),
            retention: (!seen.is_empty())
                .then(|| seen.iter().filter(|ok| **ok).count() as f64 / seen.len() as f64),
            next_due,
            new_per_day: self.new_per_day.1,
        }
    }

    // ---- Trous du répertoire

    pub fn add_position_stats(&mut self, stats: Vec<PositionStats>, reset: bool) -> Result<()> {
        if reset {
            self.replies.clear();
        }
        for s in stats {
            let pos = chess::from_key(&s.key)?;
            let mut replies = Vec::new();
            if s.total >= MIN_GAMES {
                for (uci, n) in s.moves {
                    // Lichess écrit les roques « roi prend tour » : `play` les normalise.
                    let m = chess::parse_uci(&pos, &uci)?;
                    let p = chess::play(&mut pos.clone(), m);
                    let share = n as f64 / s.total as f64;
                    replies.push(Reply { uci: p.uci, san: p.san, to_key: p.to_key, share });
                }
            }
            self.replies.insert(s.key, replies);
        }
        Ok(())
    }

    /// Cherche les réponses vues dans au moins une partie sur `one_in`.
    ///
    /// On part du début avec une probabilité de 1, partagée à chaque coup
    /// adverse selon les statistiques, et entre tes coups s'il y en a plusieurs.
    /// Les chemins qui se rejoignent s'additionnent.
    pub fn gaps(&self, side: Side, one_in: u32) -> Gaps {
        let min = 1.0 / f64::from(one_in.max(1));
        let graph = self.graph(side);
        let start = chess::start_key();
        let mut reach: HashMap<&str, f64> = HashMap::new();
        let mut waiting: HashMap<&str, f64> = HashMap::from([(start.as_str(), 1.0)]);
        // La borne protège des boucles de coups (allers-retours de cavalier).
        for _ in 0..20_000 {
            let Some((&key, &p)) =
                waiting.iter().max_by(|a, b| a.1.total_cmp(b.1).then_with(|| b.0.cmp(a.0)))
            else {
                break;
            };
            if p < min / 10.0 {
                break;
            }
            waiting.remove(key);
            *reach.entry(key).or_default() += p;
            let moves = graph.moves(key);
            if chess::turn_of(key) == side {
                for e in moves {
                    *waiting.entry(&e.to_key).or_default() += p / moves.len() as f64;
                }
            } else {
                for r in self.replies.get(key).into_iter().flatten() {
                    // Une réponse non prévue mais qui rejoint une position préparée est couverte.
                    let known = moves.iter().any(|e| e.uci == r.uci);
                    if known || !graph.moves(&r.to_key).is_empty() {
                        *waiting.entry(&r.to_key).or_default() += p * r.share;
                    }
                }
            }
        }

        let parents = graph.parents();
        // Un mat ou un pat n'attend pas de réponse.
        let playable = |k: &str| chess::from_key(k).is_ok_and(|pos| !chess::dests(&pos).is_empty());
        let open: HashSet<&str> = parents
            .keys()
            .copied()
            .filter(|k| chess::turn_of(k) == side && graph.moves(k).is_empty() && playable(k))
            .collect();
        let mut found: HashMap<&str, Gap> = HashMap::new();
        let gap = |key: &str, chance: f64, steps: Vec<(String, String)>| {
            let (path, line) = steps.into_iter().unzip();
            let unfinished = open.contains(key);
            Gap { key: key.to_string(), path, line, chance, unfinished, best: chance }
        };
        let mut merge = |to, gap: Gap| match found.get_mut(to) {
            Some(g) => {
                let (chance, best) = (g.chance + gap.chance, g.best);
                if gap.best > best {
                    *g = gap;
                }
                g.chance = chance;
            }
            None => {
                found.insert(to, gap);
            }
        };
        let (mut unknown, mut explored) = (HashMap::new(), 0);
        for (&key, &p) in &reach {
            if chess::turn_of(key) == side {
                // Position enregistrée où ta réponse manque.
                if open.contains(key) || key == start && graph.moves(key).is_empty() {
                    merge(key, gap(key, p, shortest_path(key, &parents)));
                }
                continue;
            }
            let Some(replies) = self.replies.get(key) else {
                if p >= min {
                    unknown.insert(key.to_string(), p);
                }
                continue;
            };
            explored += usize::from(p >= min);
            for r in replies {
                let saved = graph.moves(key).iter().any(|e| e.uci == r.uci);
                if !saved && graph.moves(&r.to_key).is_empty() {
                    let mut steps = shortest_path(key, &parents);
                    steps.push((r.uci.clone(), r.san.clone()));
                    merge(&r.to_key, gap(&r.to_key, p * r.share, steps));
                }
            }
        }
        let mut odds: HashMap<String, f64> = reach.iter().map(|(k, p)| (k.to_string(), *p)).collect();
        odds.extend(found.values().map(|g| (g.key.clone(), g.chance)));
        let mut gaps: Vec<Gap> = found.into_values().filter(|g| g.chance >= min).collect();
        let listed: HashSet<&str> = gaps.iter().map(|g| g.key.as_str()).collect();
        let mut unfinished: Vec<Gap> = open
            .iter()
            .filter(|k| !listed.contains(*k))
            .map(|k| gap(k, odds.get(*k).copied().unwrap_or(0.0), shortest_path(k, &parents)))
            .collect();
        for list in [&mut gaps, &mut unfinished] {
            list.sort_by(|a, b| b.chance.total_cmp(&a.chance).then_with(|| a.path.cmp(&b.path)));
        }
        let next = most_likely(&unknown, |_| true).map(|(k, _)| k.clone());
        Gaps { gaps, unfinished, next, explored, unknown, odds }
    }

    /// Fréquence d'une ligne, enregistrée ou non. Passé le seuil d'une partie
    /// sur `one_in`, on ne demande plus de statistiques.
    pub fn odds(&self, side: Side, moves: &[String], one_in: u32) -> Result<Odds> {
        let min = 1.0 / f64::from(one_in.max(1));
        let known = self.gaps(side, one_in).odds;
        let graph = self.graph(side);
        let (mut chance, mut at_most, mut crossed) = (Some(1.0), false, None);
        for (i, m) in replay_line(moves)?.1.into_iter().enumerate() {
            if chess::turn_of(&m.from_key) == side {
                // Tes coups se partagent les parties ; un nouveau s'ajoute aux autres.
                let saved = graph.moves(&m.from_key);
                let new = usize::from(!saved.iter().any(|e| e.uci == m.uci));
                chance = chance.map(|p| p / (saved.len() + new) as f64);
            } else {
                match self.replies.get(&m.from_key) {
                    None if crossed.is_some() => at_most = true,
                    None if chance.is_some() => return Ok(Odds::Need(m.from_key)),
                    Some(r) if !r.is_empty() => {
                        let share = r.iter().find(|r| r.uci == m.uci).map_or(0.0, |r| r.share);
                        chance = chance.map(|p| p * share);
                    }
                    _ if crossed.is_some() => at_most = true,
                    _ => chance = None,
                }
            }
            // D'autres ordres de coups peuvent mener ici : le total compte.
            let all = known.get(&m.to_key).copied();
            if all.is_some() && all >= chance {
                (chance, at_most) = (all, false);
            }
            crossed = chance.filter(|p| *p < min).and(crossed.or(Some(i)));
        }
        Ok(chance.map_or(Odds::Unknown, |chance| Odds::Known { chance, at_most, crossed }))
    }

    /// Le trou le plus fréquent sous la position courante, sinon sous la
    /// précédente, et ainsi de suite jusqu'au début. `skip` : trous déjà vus.
    /// `offline` : se contenter des statistiques déjà connues.
    pub fn next_gap(
        &self,
        side: Side,
        moves: &[String],
        one_in: u32,
        skip: &[String],
        offline: bool,
    ) -> Result<NextGap> {
        let all = self.gaps(side, one_in);
        let graph = self.graph(side);
        let (_, played) = replay_line(moves)?;
        let mut line = vec![chess::start_key()];
        line.extend(played.iter().map(|p| p.to_key.clone()));
        let here = line.last().cloned().unwrap_or_default();
        // Sans les statistiques en amont, on ne sait pas ce qui arrive en aval.
        if let Some(k) = line.iter().find(|k| !offline && all.unknown.contains_key(*k)) {
            return Ok(NextGap::Need(k.clone()));
        }
        for depth in (0..line.len()).rev() {
            let below = self.paths_from(&graph, &line[depth]);
            // Les trous sont déjà triés du plus fréquent au plus rare.
            let wanted = |g: &&Gap| {
                below.contains_key(&g.key) && g.key != here && !skip.contains(&g.key)
            };
            let best = all.gaps.iter().find(wanted);
            // Un trou est au plus aussi fréquent que la position dont il part :
            // inutile d'attendre les positions plus rares que le meilleur trouvé.
            let need = most_likely(&all.unknown, |k| below.contains_key(k))
                .filter(|(_, p)| !offline && best.is_none_or(|g| *p > g.chance));
            if let Some((k, _)) = need {
                return Ok(NextGap::Need(k.clone()));
            }
            // Les lignes rares à terminer viennent après les vrais trous de la branche.
            if let Some(g) = best.or_else(|| all.unfinished.iter().find(wanted)) {
                let mut path: Vec<String> = played[..depth].iter().map(|p| p.uci.clone()).collect();
                path.extend(below[&g.key].iter().cloned());
                let (chance, unfinished) = (g.chance, g.unfinished);
                return Ok(NextGap::Found { path, key: g.key.clone(), chance, unfinished });
            }
        }
        Ok(NextGap::Nothing)
    }

    /// Chemin le plus court vers chaque position sous `from`, réponses
    /// fréquentes non préparées comprises.
    fn paths_from(&self, graph: &Graph, from: &str) -> HashMap<String, Vec<String>> {
        let mut out = HashMap::from([(from.to_string(), Vec::new())]);
        let mut todo = VecDeque::from([from.to_string()]);
        while let Some(k) = todo.pop_front() {
            let path = out[&k].clone();
            let saved = graph.moves(&k).iter().map(|e| (&e.uci, &e.to_key));
            let replies = self.replies.get(&k).into_iter().flatten().map(|r| (&r.uci, &r.to_key));
            for (uci, to) in saved.chain(replies) {
                if !out.contains_key(to) {
                    let mut p = path.clone();
                    p.push(uci.clone());
                    out.insert(to.clone(), p);
                    todo.push_back(to.clone());
                }
            }
        }
        out
    }

    // ---- Fichiers et fusion

    /// Tous les fichiers. Leur contenu ne dépend que de l'état : deux appareils
    /// à jour produisent les mêmes octets.
    pub fn files(&self) -> Result<Vec<File>> {
        let mut paths: BTreeSet<String> = self.reviews.values().map(|r| month_file(r.at)).collect();
        if !self.moves.is_empty() || !self.notes.is_empty() || self.new_per_day.0 > 0 {
            paths.insert(REPERTOIRE.into());
        }
        self.write(paths)
    }

    /// Fichiers modifiés depuis le dernier appel.
    pub fn take_dirty(&mut self) -> Result<Vec<File>> {
        let paths = std::mem::take(&mut self.dirty);
        self.write(paths)
    }

    fn write(&self, paths: BTreeSet<String>) -> Result<Vec<File>> {
        let mut months: BTreeMap<String, Vec<_>> = BTreeMap::new();
        for (id, r) in &self.reviews {
            let path = month_file(r.at);
            if paths.contains(&path) {
                months.entry(path).or_default().push((
                    id.clone(), r.side, r.key.clone(), r.at, r.rating, r.played.clone(),
                ));
            }
        }
        let mut out = Vec::new();
        for (path, mut reviews) in months {
            reviews.sort_by(|a, b| (a.3, &a.0).cmp(&(b.3, &b.0)));
            let text = one_per_line(&serde_json::to_value(ReviewFile { format: FORMAT, reviews })?)?;
            out.push(File { path, text });
        }
        if paths.contains(REPERTOIRE) {
            let mut moves: Vec<_> = self
                .moves
                .iter()
                .map(|((s, k, u), m)| (*s, k.clone(), u.clone(), m.at, m.alive))
                .collect();
            moves.sort_by(|a, b| (a.3, a).cmp(&(b.3, b)));
            let mut notes: Vec<_> =
                self.notes.iter().map(|((s, k), (at, t))| (*s, k.clone(), *at, t.clone())).collect();
            notes.sort_by(|a, b| (a.2, a).cmp(&(b.2, b)));
            let file = RepertoireFile { format: FORMAT, new_per_day: self.new_per_day, moves, notes };
            let text = one_per_line(&serde_json::to_value(file)?)?;
            out.push(File { path: REPERTOIRE.into(), text });
        }
        Ok(out)
    }

    /// Fusionne des fichiers venus du stockage local ou d'un autre appareil.
    /// Rien n'est modifié si l'un d'eux est illisible. Renvoie vrai si l'état a changé.
    pub fn merge(&mut self, files: &[(String, String)]) -> Result<bool> {
        let (mut reps, mut logs) = (Vec::new(), Vec::new());
        for (path, text) in files {
            let v: serde_json::Value =
                serde_json::from_str(text).with_context(|| format!("{path} est illisible"))?;
            if v["format"].as_u64().is_some_and(|f| f > u64::from(FORMAT)) {
                bail!("{path} vient d'une version plus récente de Tabia : recharge l'application");
            }
            if path == REPERTOIRE {
                let f: RepertoireFile =
                    serde_json::from_value(v).with_context(|| format!("{path} est abîmé"))?;
                // On rejoue chaque coup : ça vérifie le fichier et retrouve la notation.
                let mut recs = Vec::with_capacity(f.moves.len());
                for (side, key, uci, at, alive) in f.moves {
                    let id = (side, key, uci);
                    if self.moves.get(&id).is_some_and(|m| (m.at, m.alive) >= (at, alive)) {
                        continue;
                    }
                    let mut pos = chess::from_key(&id.1)?;
                    let m = chess::parse_uci(&pos, &id.2)?;
                    let p = chess::play(&mut pos, m);
                    recs.push((id, MoveRec { at, alive, san: p.san, to_key: p.to_key }));
                }
                reps.push((recs, f.notes, f.new_per_day));
            } else if path.starts_with("revisions/") {
                let f: ReviewFile =
                    serde_json::from_value(v).with_context(|| format!("{path} est abîmé"))?;
                logs.extend(f.reviews);
            }
        }
        let mut changed = false;
        for (recs, notes, per_day) in reps {
            for (id, rec) in recs {
                self.last_at = self.last_at.max(rec.at);
                self.moves.insert(id, rec);
                changed = true;
            }
            for (side, key, at, text) in notes {
                self.last_at = self.last_at.max(at);
                let id = (side, key);
                if self.notes.get(&id).is_none_or(|n| (n.0, &n.1) < (at, &text)) {
                    self.notes.insert(id, (at, text));
                    changed = true;
                }
            }
            if per_day > self.new_per_day {
                self.last_at = self.last_at.max(per_day.0);
                self.new_per_day = per_day;
                changed = true;
            }
        }
        if changed {
            self.dirty.insert(REPERTOIRE.into());
        }
        let mut new_reviews = false;
        for (id, side, key, at, rating, played) in logs {
            if !self.reviews.contains_key(&id) {
                self.last_at = self.last_at.max(at);
                self.dirty.insert(month_file(at));
                self.reviews.insert(id, Review { side, key, at, rating, played });
                new_reviews = true;
            }
        }
        if new_reviews {
            self.replay_all();
        }
        Ok(changed || new_reviews)
    }

    fn replay_all(&mut self) {
        let mut log: Vec<_> = self.reviews.iter().collect();
        log.sort_by(|a, b| (a.1.at, a.0).cmp(&(b.1.at, b.0)));
        let fsrs = scheduler();
        self.replay = Replay::default();
        for (_, r) in log {
            self.replay.apply(&fsrs, r);
        }
    }
}

impl Replay {
    fn apply(&mut self, fsrs: &FSRS, r: &Review) {
        let id = (r.side, r.key.clone());
        let rating = match r.rating {
            1 => Rating::Again,
            2 => Rating::Hard,
            3 => Rating::Good,
            4 => Rating::Easy,
            _ => {
                self.cards.remove(&id);
                return;
            }
        };
        let Ok(now) = date(r.at) else { return };
        let card = self.cards.remove(&id);
        self.answers.push((r.at, card.is_none(), r.rating > 1));
        let next = fsrs.next(card.unwrap_or_else(|| new_card(now)), now, rating).card;
        self.cards.insert(id, next);
    }
}

/// L'entrée la plus probable parmi celles que `keep` retient.
fn most_likely(from: &HashMap<String, f64>, keep: impl Fn(&str) -> bool) -> Option<(&String, f64)> {
    from.iter()
        .filter(|(k, _)| keep(k))
        .map(|(k, p)| (k, *p))
        .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(b.0)))
}

/// Le chemin le plus court vers `key`, en (coup, notation).
fn shortest_path<'a>(
    key: &'a str,
    parents: &HashMap<&'a str, (&'a str, &'a Edge)>,
) -> Vec<(String, String)> {
    trace(key, parents).into_iter().map(|(_, e)| (e.uci.clone(), e.san.clone())).collect()
}

fn trace<'a>(
    mut key: &'a str,
    parents: &HashMap<&'a str, (&'a str, &'a Edge)>,
) -> Vec<(&'a str, &'a Edge)> {
    let mut steps = Vec::new();
    while let Some(step) = parents.get(key) {
        steps.push(*step);
        key = step.0;
    }
    steps.reverse();
    steps
}

/// Un ordre de coups menant à `key`, tiré au sort parmi ceux du répertoire.
/// On remonte depuis la position ; en cas d'impasse, on prend le plus court.
fn random_path<'a>(
    key: &'a str,
    incoming: &HashMap<&'a str, Vec<(&'a str, &'a Edge)>>,
    parents: &HashMap<&'a str, (&'a str, &'a Edge)>,
    now: i64,
) -> Vec<(&'a str, &'a Edge)> {
    let start = chess::start_key();
    let (mut path, mut seen, mut k) = (Vec::new(), HashSet::from([key]), key);
    while k != start {
        let options: Vec<_> =
            incoming.get(k).into_iter().flatten().filter(|(from, _)| !seen.contains(from)).collect();
        if options.is_empty() {
            return trace(key, parents);
        }
        let mut h = DefaultHasher::new();
        (key, k, now).hash(&mut h);
        let step = *options[(h.finish() % options.len() as u64) as usize];
        path.push(step);
        seen.insert(step.0);
        k = step.0;
    }
    path.reverse();
    path
}

/// JSON avec une entrée de liste par ligne, pour des différences lisibles dans git.
fn one_per_line(v: &serde_json::Value) -> Result<String> {
    let obj = v.as_object().context("objet attendu")?;
    let mut parts = Vec::new();
    for (k, v) in obj {
        let list = v.as_array().filter(|a| a.iter().any(|x| x.is_array()));
        let body = match list {
            Some(a) => {
                let rows: Vec<String> = a.iter().map(ToString::to_string).collect();
                format!("[\n{}\n]", rows.join(",\n"))
            }
            None => v.to_string(),
        };
        parts.push(format!("{}: {body}", serde_json::to_string(k)?));
    }
    Ok(format!("{{\n{}\n}}\n", parts.join(",\n")))
}

fn date(ms: i64) -> Result<DateTime<Utc>> {
    DateTime::from_timestamp_millis(ms).context("date invalide")
}

fn month_file(ms: i64) -> String {
    let d = date(ms).unwrap_or_default();
    format!("revisions/{}.json", d.format("%Y-%m"))
}

fn replay_line(moves: &[String]) -> Result<(Chess, Vec<Played>)> {
    let mut pos = Chess::default();
    let mut out = Vec::new();
    for uci in moves {
        let m = chess::parse_uci(&pos, uci)?;
        out.push(chess::play(&mut pos, m));
    }
    Ok((pos, out))
}

fn version(c: &Card) -> i64 {
    c.last_review.timestamp_millis()
}

fn new_card(now: DateTime<Utc>) -> Card {
    Card { due: now, last_review: now, ..Card::default() }
}

/// Planification en jours entiers : les ratés sont rejoués dans la même
/// séance par l'interface, sans paliers en minutes.
fn scheduler() -> FSRS {
    FSRS::new(Parameters { enable_short_term: false, seed: Seed::Empty, ..Parameters::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;
    const T0: i64 = 1_800_000_000_000;

    fn clock(now: i64) -> Clock {
        Clock { now, day_start: now - now % DAY, day_end: now - now % DAY + DAY }
    }

    fn uci(line: &str) -> Vec<String> {
        line.split(' ').filter(|s| !s.is_empty()).map(Into::into).collect()
    }

    fn add(s: &mut Core, side: Side, line: &str) -> usize {
        s.add_line(side, &uci(line), T0).unwrap()
    }

    struct QueueCard {
        side: Side,
        key: String,
        path: Vec<String>,
        answers: Vec<String>,
        is_new: bool,
        version: i64,
    }

    /// Les positions du jour, une à une.
    fn queue(s: &Core, now: i64) -> Vec<QueueCard> {
        let t = s.review(&Side::BOTH, Mode::Positions, clock(now)).unwrap();
        t.lines
            .into_iter()
            .map(|l| {
                let c = &t.cards[&l.steps[l.from].key];
                QueueCard {
                    side: l.side,
                    key: l.steps[l.from].key.clone(),
                    path: l.steps[..l.from].iter().map(|s| s.uci.clone()).collect(),
                    answers: c.answers.iter().map(|a| a.san.clone()).collect(),
                    is_new: c.kind == Kind::New,
                    version: c.version,
                }
            })
            .collect()
    }

    /// Les lignes d'un entraînement, avec [ ] autour de ce qui est demandé.
    fn lines(t: &Training) -> Vec<String> {
        let step = |l: &TrainLine, i: usize| {
            let s = &l.steps[i];
            let asked = i >= l.from && t.cards.get(&s.key).is_some_and(|c| c.kind != Kind::Locked);
            if asked { format!("[{}]", s.san) } else { s.san.clone() }
        };
        t.lines.iter().map(|l| (0..l.steps.len()).map(|i| step(l, i)).collect::<Vec<_>>().join(" ")).collect()
    }

    fn answer(s: &mut Core, id: &str, c: &QueueCard, rating: u8, now: i64) -> bool {
        let a = Answered {
            id: id.into(),
            side: c.side,
            key: c.key.clone(),
            rating,
            played: String::new(),
            version: c.version,
        };
        s.answer(a, now).unwrap().is_some()
    }

    fn delete(s: &mut Core, line: &str, m: &str, now: i64) -> usize {
        let key = s.line(Side::White, &uci(line)).unwrap().key;
        s.delete_move(Side::White, &key, m, format!("del{now}"), now)
    }

    fn edges(s: &Core, side: Side) -> HashSet<(Side, String, String)> {
        s.graph(side).edge_ids(side).collect()
    }

    fn pull(to: &mut Core, from: &Core) -> bool {
        let f: Vec<_> = from.files().unwrap().into_iter().map(|f| (f.path, f.text)).collect();
        to.merge(&f).unwrap()
    }

    fn texts(s: &Core) -> Vec<(String, String)> {
        s.files().unwrap().into_iter().map(|f| (f.path, f.text)).collect()
    }

    #[test]
    fn transpositions_share_one_position() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3 g8f6 c1g5");
        // Même position par l'ordre anglais : seul le chemin s'ajoute.
        assert_eq!(add(&mut s, Side::White, "c2c4 e7e6 d2d4 d7d5 b1c3 g8f6 c1g5"), 4);
        let v = s.line(Side::White, &uci("c2c4 e7e6 d2d4 d7d5")).unwrap();
        assert_eq!(v.moves[0].san, "Nc3");
    }

    #[test]
    fn delete_keeps_what_a_transposition_still_reaches() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3");
        add(&mut s, Side::White, "c2c4 e7e6 d2d4 d7d5 b1c3");
        assert_eq!(s.count_delete(Side::White, &chess::start_key(), "c2c4"), 4);
        assert_eq!(edges(&s, Side::White).len(), 9);
        assert_eq!(delete(&mut s, "", "c2c4", T0 + 1), 4);
        assert_eq!(edges(&s, Side::White).len(), 5);
        assert_eq!(delete(&mut s, "", "d2d4", T0 + 2), 5);
        assert_eq!(delete(&mut s, "", "d2d4", T0 + 3), 0);
    }

    #[test]
    fn review_varies_the_move_order() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 g8f6 c2c4 e7e6 g1f3 d7d5 b1c3");
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 g1f3 g8f6 b1c3");
        // Un aller-retour de cavalier crée une boucle : le tirage doit en sortir.
        add(&mut s, Side::White, "d2d4 g8f6 g1f3 f6g8 f3g1 g8f6 c2c4");
        let target = s.line(Side::White, &uci("d2d4 g8f6 c2c4 e7e6 g1f3 d7d5")).unwrap().key;
        let mut seen = HashSet::new();
        for i in 0..200 {
            for c in queue(&s, T0 + i) {
                let v = s.line(Side::White, &c.path).unwrap();
                assert_eq!(v.key, c.key, "le chemin mène bien à la carte");
                assert!(v.nodes.iter().all(|n| n.saved));
                if c.key == target {
                    seen.insert(c.path);
                }
            }
        }
        assert!(seen.contains(&uci("d2d4 g8f6 c2c4 e7e6 g1f3 d7d5")));
        assert!(seen.contains(&uci("d2d4 d7d5 c2c4 e7e6 g1f3 g8f6")));
    }

    #[test]
    fn only_own_moves_become_cards() {
        let mut s = Core::default();
        add(&mut s, Side::Black, "e2e4 c7c6 d2d4 d7d5 b1c3");
        let q = queue(&s, T0);
        let sans: Vec<_> = q.iter().map(|c| c.answers[0].as_str()).collect();
        assert_eq!(sans, ["c6", "d5"]);
        assert_eq!(q[1].path, ["e2e4", "c7c6", "d2d4"]);
        assert_eq!(q[1].path.last().map(String::as_str), Some("d2d4"));
    }

    #[test]
    fn review_schedules_and_ignores_stale_cards() {
        let mut s = Core::default();
        add(&mut s, Side::White, "e2e4");
        let c = queue(&s, T0).remove(0);
        assert!(c.is_new);
        assert!(answer(&mut s, "a", &c, 3, T0));
        assert!(!answer(&mut s, "b", &c, 1, T0), "carte périmée");
        assert!(queue(&s, T0).is_empty());

        let days = |s: &Core| s.card(Side::White, &c.key).unwrap().scheduled_days;
        let first = days(&s);
        let later = T0 + DAY * first;
        let c2 = queue(&s, later).remove(0);
        assert!(!c2.is_new);
        assert!(answer(&mut s, "c", &c2, 3, later) && days(&s) > first);
        assert_eq!(s.stats(clock(later)).reviewed_today, 1);
    }

    #[test]
    fn new_cards_respect_the_daily_limit() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3 g8f6 c1g5");
        s.set_new_per_day(2, T0);
        let q = queue(&s, T0);
        assert_eq!(q.len(), 2);
        answer(&mut s, "a", &q[0], 3, T0);
        assert_eq!(queue(&s, T0).len(), 1);
        assert_eq!(s.stats(clock(T0)).sides[0].new_today, 1);
        assert_eq!(queue(&s, T0 + DAY).len(), 2);
    }

    #[test]
    fn deleting_your_move_resets_the_card() {
        let mut s = Core::default();
        add(&mut s, Side::White, "e2e4");
        let c = queue(&s, T0).remove(0);
        answer(&mut s, "a", &c, 4, T0);
        delete(&mut s, "", "e2e4", T0 + 5);
        add(&mut s, Side::White, "d2d4");
        assert!(queue(&s, T0 + 9)[0].is_new);
        let mut other = Core::default();
        pull(&mut other, &s);
        assert!(queue(&other, T0 + 9)[0].is_new);
    }

    #[test]
    fn castling_and_promotion_round_trip() {
        let mut s = Core::default();
        add(&mut s, Side::White, "e2e4 e7e5 g1f3 b8c6 f1c4 f8c5 e1g1");
        // Le roque « roi prend tour » doit donner le même coup.
        assert_eq!(add(&mut s, Side::White, "e2e4 e7e5 g1f3 b8c6 f1c4 f8c5 e1h1"), 0);
        add(&mut s, Side::White, "a2a4 b7b5 a4b5 a7a6 b5a6 c8b7 a6b7 h7h6 b7a8n");
        let mut t = Core::default();
        pull(&mut t, &s);
        assert_eq!(edges(&s, Side::White), edges(&t, Side::White));
    }

    #[test]
    fn export_then_import_restores_everything() {
        let mut s = Core::default();
        let pgn = "1. d4 {Gambit dame} d5 (1... Nf6 2. c4 e6 3. Nc3 Bb4 (3... d5 4. Bg5)) \
                   2. c4 e6 (2... c6 {Slave} 3. Nf3) (2... dxc4 3. e4) 3. Nc3 Nf6 4. Bg5 Be7 *\n\n\
                   1. c4 e6 2. d4 d5 *";
        let r = s.import(Side::White, pgn, 80, T0).unwrap();
        assert_eq!((r.games, r.errors), (2, 0));
        let text = s.export(Side::White);
        let mut t = Core::default();
        let r2 = t.import(Side::White, &text, 200, T0).unwrap();
        assert_eq!(r2.errors, 0, "{text}");
        assert_eq!(edges(&s, Side::White), edges(&t, Side::White), "{text}");
        assert_eq!(t.export(Side::White).matches('{').count(), 2);
        assert_eq!(t.import(Side::White, &text, 200, T0).unwrap().added, 0);
    }

    #[test]
    fn training_follows_lines_and_covers_each_position_once() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3");
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 c7c6 g1f3");
        add(&mut s, Side::White, "d2d4 g8f6 c2c4");
        let review = |s: &Core, mode, now| s.review(&[Side::White], mode, clock(now)).unwrap();
        assert_eq!(lines(&review(&s, Mode::Lines, T0)), [
            "[d4] d5 [c4] e6 [Nc3]",
            "[d4] d5 [c4] c6 [Nf3]",
            "[d4] Nf6 [c4]",
        ]);
        assert_eq!(review(&s, Mode::Positions, T0).lines.len(), 5);

        // Limite du jour : le reste n'est pas demandé, même sur le chemin.
        s.set_new_per_day(2, T0);
        let t = review(&s, Mode::Lines, T0);
        assert_eq!(lines(&t), ["[d4] d5 [c4]"]);
        assert!(t.cards.values().all(|c| c.kind == Kind::New));

        // Une position sue reste sur le chemin de celles à voir.
        let q = queue(&s, T0);
        answer(&mut s, "a", &q[0], 3, T0);
        let t = review(&s, Mode::Lines, T0);
        assert_eq!(lines(&t), ["[d4] d5 [c4]"]);
        assert_eq!(t.cards[&q[0].key].kind, Kind::Known);
        assert_eq!(t.cards[&q[1].key].kind, Kind::New);
        answer(&mut s, "b", &q[1], 1, T0);
        assert!(review(&s, Mode::Lines, T0).lines.is_empty());
        let t = review(&s, Mode::Lines, T0 + DAY);
        assert_eq!(t.cards[&q[1].key].kind, Kind::Due);
    }

    #[test]
    fn drill_covers_everything_below_a_position() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3");
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 c7c6 g1f3");
        add(&mut s, Side::White, "d2d4 g8f6 c2c4");
        let drill = |line: &str, mode| s.drill(Side::White, &uci(line), mode, clock(T0)).unwrap();
        assert_eq!(lines(&drill("d2d4 d7d5", Mode::Lines)), [
            "d4 d5 [c4] e6 [Nc3]",
            "d4 d5 [c4] c6 [Nf3]",
        ]);
        assert_eq!(lines(&drill("d2d4 d7d5", Mode::Positions)), [
            "d4 d5 [c4]",
            "d4 d5 c4 e6 [Nc3]",
            "d4 d5 c4 c6 [Nf3]",
        ]);
        assert_eq!(drill("", Mode::Lines).lines.len(), 3);
        assert!(drill("e2e4", Mode::Lines).lines.is_empty());
        // Boucle de coups : la recherche s'arrête et n'oublie rien.
        let mut t = Core::default();
        add(&mut t, Side::White, "g1f3 g8f6 f3g1 f6g8 e2e4 e7e5 g1f3");
        let d = t.drill(Side::White, &[], Mode::Lines, clock(T0)).unwrap();
        assert_eq!(d.cards.len(), 3);
    }

    #[test]
    fn drill_ignores_the_daily_limit_and_knows_what_is_due() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3");
        s.set_new_per_day(0, T0);
        let kinds = |s: &Core, now| {
            let t = s.drill(Side::White, &[], Mode::Lines, clock(now)).unwrap();
            let l = &t.lines[0];
            l.steps.iter().filter_map(|x| t.cards.get(&x.key)).map(|c| (c.kind, c.version)).collect::<Vec<_>>()
        };
        let before = kinds(&s, T0);
        assert!(before.len() == 3 && before.iter().all(|(k, _)| *k == Kind::New));
        let key = s.drill(Side::White, &[], Mode::Lines, clock(T0)).unwrap().lines[0].steps[0].key.clone();
        let a = Answered { id: "a".into(), side: Side::White, key, version: 0, rating: 3, played: "d2d4".into() };
        assert!(s.answer(a, T0).unwrap().is_some());
        assert_eq!(s.stats(clock(T0)).sides[0].learned, 1);
        assert_eq!(kinds(&s, T0)[0].0, Kind::Known);
        assert_eq!(kinds(&s, T0 + 60 * 86_400_000)[0].0, Kind::Due);
    }

    #[test]
    fn a_new_move_order_reports_the_known_one() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3");
        let known = |s: &Core, line: &str| {
            let t = s.line(Side::White, &uci(line)).unwrap().transposes;
            t.map(|t| t.into_iter().map(|(_, san)| san).collect::<Vec<_>>().join(" "))
        };
        assert_eq!(known(&s, "c2c4 e7e6 d2d4 d7d5"), Some("d4 d5 c4 e6".into()));
        // Ni avant la rencontre, ni après, ni sur une ligne connue.
        assert_eq!(known(&s, "c2c4 e7e6 d2d4"), None);
        assert_eq!(known(&s, "c2c4 e7e6 d2d4 d7d5 b1c3"), None);
        assert_eq!(known(&s, "d2d4 d7d5 c2c4 e7e6"), None);
        assert_eq!(known(&s, "d2d4 d7d5 c2c4 c7c6"), None);
        // L'autre couleur est un répertoire à part.
        assert!(s.line(Side::Black, &uci("c2c4 e7e6 d2d4 d7d5")).unwrap().transposes.is_none());
        add(&mut s, Side::White, "c2c4 e7e6 d2d4 d7d5");
        assert_eq!(known(&s, "c2c4 e7e6 d2d4 d7d5"), None);
    }

    fn stats(s: &mut Core, line: &str, total: u64, moves: &[(&str, u64)]) {
        let key = s.line(Side::White, &uci(line)).unwrap().key;
        let moves = moves.iter().map(|(m, n)| (m.to_string(), *n)).collect();
        s.add_position_stats(vec![PositionStats { key, total, moves }], false).unwrap();
    }

    fn found(g: &Gaps) -> Vec<(String, i64)> {
        g.gaps.iter().map(|g| (g.line.join(" "), (g.chance * 1000.0).round() as i64)).collect()
    }

    #[test]
    fn gaps_are_ranked_by_how_often_they_happen() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3");
        let g = s.gaps(Side::White, 20);
        assert!(g.gaps.is_empty());
        assert_eq!(g.next, Some(s.line(Side::White, &uci("d2d4")).unwrap().key));

        stats(&mut s, "d2d4", 1000, &[("d7d5", 500), ("g8f6", 400), ("f7f5", 60), ("a7a6", 20)]);
        assert_eq!(found(&s.gaps(Side::White, 20)), [("d4 Nf6".into(), 400), ("d4 f5".into(), 60)]);

        stats(&mut s, "d2d4 d7d5 c2c4", 1000, &[("e7e6", 600), ("c7c6", 300), ("d5c4", 80)]);
        // Trop peu de parties : la position compte comme vue, sans trou.
        stats(&mut s, "d2d4 d7d5 c2c4 e7e6 b1c3", 10, &[("g8f6", 10)]);
        let g = s.gaps(Side::White, 20);
        assert_eq!(
            found(&g),
            [("d4 Nf6".into(), 400), ("d4 d5 c4 c6".into(), 150), ("d4 f5".into(), 60)]
        );
        assert_eq!((g.next, g.explored), (None, 3));
    }

    #[test]
    fn a_line_left_on_their_move_is_never_forgotten() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4");
        add(&mut s, Side::White, "d2d4 h7h5");
        add(&mut s, Side::White, "f2f3 e7e5 g2g4 d8h4"); // mat : rien à répondre
        let left = |g: &Gaps| g.unfinished.iter().map(|g| g.line.join(" ")).collect::<Vec<_>>();
        let next = |s: &Core, skip: &[String]| s.next_gap(Side::White, &uci("d2d4 d7d5 c2c4"), 20, skip, true).unwrap();
        // Même sans statistiques.
        assert_eq!(left(&s.gaps(Side::White, 20)), ["d4 h5"]);
        let NextGap::Found { path, key, unfinished, .. } = next(&s, &[]) else { panic!() };
        assert_eq!((path.join(" ").as_str(), unfinished), ("d2d4 h7h5", true));
        assert_eq!(next(&s, &[key]), NextGap::Nothing);
        // Fréquente, elle rejoint les autres trous, sans doublon.
        stats(&mut s, "d2d4", 1000, &[("d7d5", 500), ("h7h5", 400)]);
        let g = s.gaps(Side::White, 20);
        assert!(left(&g).is_empty() && g.gaps.iter().any(|g| g.unfinished && g.line == ["d4", "h5"]));
        stats(&mut s, "d2d4", 1000, &[("d7d5", 500), ("h7h5", 1)]);
        assert_eq!(left(&s.gaps(Side::White, 20)), ["d4 h5"]);
        // Terminée, elle disparaît.
        add(&mut s, Side::White, "d2d4 h7h5 e2e4");
        assert!(left(&s.gaps(Side::White, 20)).is_empty());
    }

    #[test]
    fn a_line_tells_when_it_becomes_rare() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3");
        let odds = |s: &Core, line: &str| match s.odds(Side::White, &uci(line), 20).unwrap() {
            Odds::Known { chance, at_most, crossed } => {
                format!("{}{:.0} {crossed:?}", if at_most { "<" } else { "" }, chance * 1000.0)
            }
            Odds::Need(k) => k,
            Odds::Unknown => "?".into(),
        };
        let key = |s: &Core, line: &str| s.line(Side::White, &uci(line)).unwrap().key;
        assert_eq!(odds(&s, "d2d4"), "1000 None");
        assert_eq!(odds(&s, "d2d4 d7d5"), key(&s, "d2d4"));
        stats(&mut s, "d2d4", 1000, &[("d7d5", 500), ("g8f6", 400), ("f7f5", 40), ("e7e6", 60)]);
        assert_eq!(odds(&s, "d2d4 d7d5 c2c4"), "500 None");
        // Sous 1 sur 20 : le coup est signalé, et la suite ne demande plus rien.
        assert_eq!(odds(&s, "d2d4 f7f5"), "40 Some(1)");
        assert_eq!(odds(&s, "d2d4 f7f5 g2g3"), "40 Some(1)");
        assert_eq!(odds(&s, "d2d4 f7f5 g2g3 g8f6"), "<40 Some(1)");
        // Un coup jamais vu.
        assert_eq!(odds(&s, "d2d4 h7h5"), "0 Some(1)");
        // Un deuxième coup à toi, pas encore enregistré, partage les parties.
        assert_eq!(odds(&s, "d2d4 d7d5 g1f3"), "250 None");
        // Position trop peu jouée pour conclure.
        stats(&mut s, "d2d4 g8f6 a2a3", 10, &[("e7e6", 10)]);
        assert_eq!(odds(&s, "d2d4 g8f6 a2a3 e7e6"), "?");
        // Par transposition, la position est plus fréquente que cette seule ligne.
        stats(&mut s, "d2d4 d7d5 c2c4", 1000, &[("e7e6", 600)]);
        stats(&mut s, "d2d4 e7e6 c2c4", 1000, &[("d7d5", 500)]);
        assert_eq!(odds(&s, "d2d4 e7e6 c2c4 d7d5"), "300 None");
        assert_eq!(odds(&s, "d2d4 e7e6 c2c4 d7d5 b1c3"), "300 None");
    }

    #[test]
    fn next_gap_stays_in_the_branch_then_climbs() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3");
        let next = |s: &Core, line: &str, skip: &[String], offline| {
            s.next_gap(Side::White, &uci(line), 20, skip, offline).unwrap()
        };
        let need = |s: &Core, line: &str| {
            NextGap::Need(s.line(Side::White, &uci(line)).unwrap().key)
        };
        let path = |g: &NextGap| match g {
            NextGap::Found { path, .. } => path.join(" "),
            other => format!("{other:?}"),
        };
        let deep = "d2d4 d7d5 c2c4";
        // Il faut d'abord savoir à quelle fréquence on arrive ici.
        assert_eq!(next(&s, deep, &[], false), need(&s, "d2d4"));
        assert_eq!(next(&s, deep, &[], true), NextGap::Nothing);
        stats(&mut s, "d2d4", 1000, &[("d7d5", 500), ("g8f6", 400), ("f7f5", 60)]);
        assert_eq!(next(&s, deep, &[], false), need(&s, deep));
        stats(&mut s, deep, 1000, &[("e7e6", 200), ("c7c6", 500), ("d5c4", 200)]);

        // 2... c6 (25 %) suffit : la position après 3. Cc3 (10 %) attendra.
        let g = next(&s, deep, &[], false);
        assert_eq!(path(&g), "d2d4 d7d5 c2c4 c7c6");
        // Depuis ce trou, on remonte d'un cran, pas jusqu'à 1... Cf6 (40 %).
        let at = "d2d4 d7d5 c2c4 c7c6";
        assert_eq!(next(&s, at, &[], false), NextGap::Found {
            path: uci("d2d4 d7d5 c2c4 d5c4"),
            key: s.line(Side::White, &uci("d2d4 d7d5 c2c4 d5c4")).unwrap().key,
            chance: 0.1,
            unfinished: false,
        });
        // Les trous passés ne reviennent pas ; la branche finie, on en sort.
        let keys: Vec<String> = [at, "d2d4 d7d5 c2c4 d5c4"]
            .map(|l| s.line(Side::White, &uci(l)).unwrap().key)
            .to_vec();
        assert_eq!(next(&s, at, &keys, false), need(&s, "d2d4 d7d5 c2c4 e7e6 b1c3"));
        assert_eq!(path(&next(&s, at, &keys, true)), "d2d4 g8f6");
        assert_eq!(path(&next(&s, "", &[], true)), "d2d4 g8f6");
    }

    #[test]
    fn a_reply_that_transposes_is_not_a_gap() {
        let mut s = Core::default();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3");
        add(&mut s, Side::White, "d2d4 e7e6 c2c4");
        stats(&mut s, "d2d4", 100, &[("d7d5", 50), ("e7e6", 50)]);
        stats(&mut s, "d2d4 d7d5 c2c4", 100, &[("e7e6", 100)]);
        // 2... d5 rejoint le gambit dame refusé, déjà préparé.
        stats(&mut s, "d2d4 e7e6 c2c4", 100, &[("d7d5", 80), ("b7b6", 20)]);
        stats(&mut s, "d2d4 d7d5 c2c4 e7e6 b1c3", 100, &[("g8f6", 100)]);
        // 50 % + 40 % par la transposition.
        assert_eq!(
            found(&s.gaps(Side::White, 20)),
            [("d4 d5 c4 e6 Nc3 Nf6".into(), 900), ("d4 e6 c4 b6".into(), 100)]
        );
    }

    #[test]
    fn a_saved_reply_without_your_answer_is_a_gap() {
        let mut s = Core::default();
        add(&mut s, Side::White, "e2e4 e7e5");
        stats(&mut s, "e2e4", 100, &[("e7e5", 40), ("c7c5", 60)]);
        assert_eq!(found(&s.gaps(Side::White, 10)), [("e4 c5".into(), 600), ("e4 e5".into(), 400)]);
        // Répertoire vide : il manque le premier coup des Blancs.
        assert_eq!(found(&Core::default().gaps(Side::White, 10)), [(String::new(), 1000)]);
    }

    #[test]
    fn castling_from_lichess_matches_the_repertoire() {
        let mut s = Core::default();
        let line = "e2e4 e7e5 g1f3 b8c6 f1c4 g8f6 d2d3 f8c5 c2c3";
        add(&mut s, Side::White, &format!("{line} e8g8 e1g1"));
        stats(&mut s, line, 100, &[("e8h8", 100)]);
        let key = s.line(Side::White, &uci(line)).unwrap().key;
        assert_eq!(s.replies[&key][0].uci, "e8g8");
    }

    #[test]
    fn two_devices_converge() {
        let mut pc = Core::default();
        add(&mut pc, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3");
        let mut tel = Core::default();
        assert!(pull(&mut tel, &pc));

        // Chacun travaille hors connexion.
        let q = queue(&pc, T0);
        answer(&mut pc, "pc1", &q[0], 3, T0 + 10);
        delete(&mut pc, "d2d4 d7d5 c2c4", "e7e6", T0 + 20);
        answer(&mut tel, "tel1", &q[1], 1, T0 + 15);
        answer(&mut tel, "tel2", &q[0], 3, T0 + 30); // la même carte des deux côtés
        tel.add_line(Side::White, &uci("d2d4 g8f6 c2c4"), T0 + 40).unwrap();
        tel.set_note(Side::White, &q[0].key, "départ", T0 + 50).unwrap();

        pull(&mut pc, &tel);
        pull(&mut tel, &pc);
        assert_eq!(texts(&pc), texts(&tel));
        assert!(!pull(&mut pc, &tel), "une seconde fusion ne change rien");
        assert_eq!(pc.stats(clock(T0 + 60)).reviewed_today, 3);
        // La suppression tient, l'ajout de l'autre appareil aussi.
        assert_eq!(edges(&tel, Side::White).len(), 5);
        assert_eq!(tel.stats(clock(T0 + 60)).sides[0].learned, 2);
    }

    #[test]
    fn a_move_can_come_back_after_deletion() {
        let mut a = Core::default();
        add(&mut a, Side::White, "e2e4");
        let mut b = Core::default();
        pull(&mut b, &a);
        delete(&mut a, "", "e2e4", T0 + 5);
        pull(&mut b, &a);
        assert!(edges(&b, Side::White).is_empty());
        // L'horloge de b retarde : l'ajout passe quand même après la suppression.
        b.add_line(Side::White, &uci("e2e4"), T0 - DAY).unwrap();
        pull(&mut a, &b);
        assert_eq!(edges(&a, Side::White).len(), 1);
    }

    #[test]
    fn unreadable_files_change_nothing() {
        let mut s = Core::default();
        add(&mut s, Side::White, "e2e4");
        let mut t = Core::default();
        let mut files = texts(&s);
        files.push(("revisions/2026-01.json".into(), "{".into()));
        assert!(t.merge(&files).is_err());
        assert!(t.files().unwrap().is_empty());
        let newer = [(REPERTOIRE.to_string(), "{\"format\": 2}".to_string())];
        assert!(t.merge(&newer).unwrap_err().to_string().contains("plus récente"));
    }
}
