//! Base SQLite : coups du répertoire, notes, cartes FSRS et historique.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone, Utc};
use rs_fsrs::{Card, FSRS, Parameters, Rating};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use shakmaty::{Chess, Position};

use crate::{
    chess::{self, Played, Side},
    pgn,
};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS moves (
  id INTEGER PRIMARY KEY,
  side TEXT NOT NULL,
  from_key TEXT NOT NULL,
  uci TEXT NOT NULL,
  san TEXT NOT NULL,
  to_key TEXT NOT NULL,
  UNIQUE (side, from_key, uci)
);
CREATE TABLE IF NOT EXISTS notes (
  side TEXT NOT NULL, key TEXT NOT NULL, text TEXT NOT NULL,
  PRIMARY KEY (side, key)
);
CREATE TABLE IF NOT EXISTS cards (
  side TEXT NOT NULL, key TEXT NOT NULL,
  data TEXT NOT NULL,
  PRIMARY KEY (side, key)
);
-- Journal en ajout seul : il permettra de recalculer les cartes ou de
-- synchroniser un mode hors ligne.
CREATE TABLE IF NOT EXISTS reviews (
  id TEXT PRIMARY KEY,
  side TEXT NOT NULL, key TEXT NOT NULL,
  at INTEGER NOT NULL,
  rating INTEGER NOT NULL,
  played TEXT NOT NULL,
  was_new INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS reviews_at ON reviews (at);
CREATE TABLE IF NOT EXISTS settings (name TEXT PRIMARY KEY, value TEXT NOT NULL);
PRAGMA user_version = 1;
";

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
    fn line_order(&self) -> Vec<String> {
        let start = chess::start_key();
        let (mut seen, mut out, mut todo) = (HashSet::new(), Vec::new(), vec![start]);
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
        let start = chess::start_key();
        let mut out = HashMap::new();
        let Some((start, _)) = self.0.get_key_value(&start) else { return out };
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
    pub dests: std::collections::BTreeMap<String, Vec<String>>,
    pub moves: Vec<Choice>,
    pub note: String,
    pub due: Option<DateTime<Utc>>,
}

#[derive(Serialize)]
pub struct Answer {
    pub uci: String,
    pub san: String,
    pub key: String,
}

#[derive(Serialize)]
pub struct QueueCard {
    pub side: Side,
    pub key: String,
    pub previous_key: Option<String>,
    pub last_move: Option<String>,
    pub check: bool,
    pub line: Vec<String>,
    /// Même ligne en UCI, pour l'ouvrir dans le répertoire.
    pub path: Vec<String>,
    pub dests: std::collections::BTreeMap<String, Vec<String>>,
    pub answers: Vec<Answer>,
    /// Jours avant la prochaine révision pour À revoir, Difficile, Bien, Facile.
    pub intervals: [i64; 4],
    pub is_new: bool,
    pub version: i64,
    pub note: String,
}

#[derive(Serialize)]
pub struct Queue {
    pub cards: Vec<QueueCard>,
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
    pub reviewed_today: i64,
    /// Part de réponses justes sur 30 jours, hors premières fois.
    pub retention: Option<f64>,
    pub next_due: Option<DateTime<Utc>>,
    pub new_per_day: usize,
}

#[derive(Deserialize)]
pub struct Review {
    /// Identifiant choisi par l'appareil : un renvoi réseau n'est compté qu'une fois.
    pub id: String,
    pub side: Side,
    pub key: String,
    pub rating: u8,
    pub played: String,
    pub version: i64,
}

#[derive(Serialize)]
pub struct ReviewResult {
    pub recorded: bool,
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

pub struct Store {
    db: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path).with_context(|| format!("ouverture de {path:?}"))?)
    }

    #[cfg(test)]
    pub fn memory() -> Self {
        Self::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn init(db: Connection) -> Result<Self> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.execute_batch(SCHEMA)?;
        Ok(Self { db })
    }

    /// Copie cohérente de la base, une par jour, en gardant les `keep` dernières.
    pub fn backup(&self, dir: &Path, keep: usize) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let file = dir.join(format!("tabia-{}.db", Local::now().format("%Y-%m-%d")));
        if file.exists() {
            return Ok(());
        }
        let tmp = dir.join("en-cours.tmp");
        let _ = std::fs::remove_file(&tmp);
        self.db.execute("VACUUM INTO ?1", [tmp.to_str().context("chemin non UTF-8")?])?;
        std::fs::rename(&tmp, &file)?;
        let mut old: Vec<_> = std::fs::read_dir(dir)?
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| {
                let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                n.starts_with("tabia-") && n.ends_with(".db")
            })
            .collect();
        old.sort();
        for p in old.iter().rev().skip(keep) {
            std::fs::remove_file(p)?;
        }
        Ok(())
    }

    pub fn graph(&self, side: Side) -> Result<Graph> {
        load_graph(&self.db, side)
    }

    pub fn notes(&self, side: Side) -> Result<HashMap<String, String>> {
        let mut q = self.db.prepare("SELECT key, text FROM notes WHERE side = ?1")?;
        let rows = q.query_map([side.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn cards(&self, side: Side) -> Result<HashMap<String, Card>> {
        let mut q = self.db.prepare("SELECT key, data FROM cards WHERE side = ?1")?;
        let rows = q.query_map([side.as_str()], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?;
        rows.map(|r| {
            let (k, d) = r?;
            Ok((k, serde_json::from_str(&d)?))
        })
        .collect()
    }

    fn card(&self, side: Side, key: &str) -> Result<Option<Card>> {
        let data: Option<String> = self
            .db
            .query_row(
                "SELECT data FROM cards WHERE side = ?1 AND key = ?2",
                [side.as_str(), key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(data.map(|d| serde_json::from_str(&d)).transpose()?)
    }

    pub fn line(&self, side: Side, moves: &[String]) -> Result<LineView> {
        let graph = self.graph(side)?;
        let (pos, played) = replay(moves)?;
        let nodes = played
            .into_iter()
            .map(|p| Node {
                saved: graph.moves(&p.from_key).iter().any(|e| e.uci == p.uci),
                uci: p.uci,
                san: p.san,
                key: p.to_key,
            })
            .collect();
        let key = chess::key(&pos);
        let moves = graph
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
        let note = self.notes(side)?.remove(&key).unwrap_or_default();
        let due = if graph.moves(&key).is_empty() { None } else { self.card(side, &key)?.map(|c| c.due) };
        Ok(LineView {
            nodes,
            turn: pos.turn().into(),
            check: pos.is_check(),
            dests: chess::dests(&pos),
            moves,
            note,
            due,
            key,
        })
    }

    pub fn add_line(&mut self, side: Side, moves: &[String]) -> Result<usize> {
        let (_, played) = replay(moves)?;
        let tx = self.db.transaction()?;
        let added = insert_moves(&tx, side, &played)?;
        tx.commit()?;
        Ok(added)
    }

    /// Supprime un coup et tout ce qui n'est plus atteignable sans lui.
    /// Avec `dry_run`, compte seulement les coups qui disparaîtraient.
    pub fn delete_move(&mut self, side: Side, key: &str, uci: &str, dry_run: bool) -> Result<usize> {
        let tx = self.db.transaction()?;
        let mut removed = tx.execute(
            "DELETE FROM moves WHERE side = ?1 AND from_key = ?2 AND uci = ?3",
            [side.as_str(), key, uci],
        )?;
        if removed == 0 {
            return Ok(0);
        }
        let graph = load_graph(&tx, side)?;
        let alive = graph.reachable(&chess::start_key());
        for k in graph.0.keys().filter(|k| !alive.contains(*k)) {
            removed += tx.execute(
                "DELETE FROM moves WHERE side = ?1 AND from_key = ?2",
                [side.as_str(), k],
            )?;
        }
        if chess::turn_of(key) == side {
            // La bonne réponse a changé : la carte repart de zéro.
            tx.execute("DELETE FROM cards WHERE side = ?1 AND key = ?2", [side.as_str(), key])?;
        }
        if dry_run {
            tx.rollback()?;
        } else {
            tx.commit()?;
        }
        Ok(removed)
    }

    pub fn set_note(&self, side: Side, key: &str, text: &str) -> Result<()> {
        chess::from_key(key)?;
        let text = text.trim();
        if text.is_empty() {
            self.db.execute("DELETE FROM notes WHERE side = ?1 AND key = ?2", [side.as_str(), key])?;
        } else {
            self.db.execute(
                "INSERT OR REPLACE INTO notes (side, key, text) VALUES (?1, ?2, ?3)",
                [side.as_str(), key, text],
            )?;
        }
        Ok(())
    }

    pub fn import(&mut self, side: Side, text: &str, max_ply: usize) -> Result<ImportReport> {
        let parsed = pgn::parse(text, max_ply)?;
        let notes = self.notes(side)?;
        let tx = self.db.transaction()?;
        let added = insert_moves(&tx, side, &parsed.moves)?;
        let mut merged: HashMap<&str, String> = HashMap::new();
        for (key, text) in &parsed.notes {
            let n = merged
                .entry(key)
                .or_insert_with(|| notes.get(key).cloned().unwrap_or_default());
            if !n.contains(text.as_str()) {
                if !n.is_empty() {
                    n.push('\n');
                }
                n.push_str(text);
            }
        }
        for (key, text) in merged {
            tx.execute(
                "INSERT OR REPLACE INTO notes (side, key, text) VALUES (?1, ?2, ?3)",
                [side.as_str(), key, &text],
            )?;
        }
        tx.commit()?;
        Ok(ImportReport {
            added,
            known: parsed.moves.len() - added,
            games: parsed.games,
            skipped_games: parsed.skipped_games,
            errors: parsed.errors,
            truncated: parsed.truncated,
            ambiguous: ambiguous(&self.graph(side)?, side),
        })
    }

    pub fn export(&self, side: Side) -> Result<String> {
        let title = match side {
            Side::White => "Répertoire blanc",
            Side::Black => "Répertoire noir",
        };
        Ok(pgn::export(&self.graph(side)?, &self.notes(side)?, title))
    }

    pub fn new_per_day(&self) -> Result<usize> {
        let v: Option<String> = self
            .db
            .query_row("SELECT value FROM settings WHERE name = 'new_per_day'", [], |r| r.get(0))
            .optional()?;
        Ok(v.and_then(|v| v.parse().ok()).unwrap_or(20))
    }

    pub fn set_new_per_day(&self, n: usize) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO settings (name, value) VALUES ('new_per_day', ?1)",
            [n.min(9999).to_string()],
        )?;
        Ok(())
    }

    fn new_left(&self, now: DateTime<Utc>) -> Result<usize> {
        let done: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM reviews WHERE was_new = 1 AND at >= ?1",
            [day_start(now).timestamp_millis()],
            |r| r.get(0),
        )?;
        Ok(self.new_per_day()?.saturating_sub(done as usize))
    }

    pub fn queue(&self, sides: &[Side], now: DateTime<Utc>) -> Result<Queue> {
        let fsrs = scheduler();
        let day_end = day_start(now) + Duration::days(1);
        let mut new_left = self.new_left(now)?;
        let (mut due, mut fresh) = (Vec::new(), Vec::new());
        for &side in sides {
            let graph = self.graph(side)?;
            let cards = self.cards(side)?;
            let notes = self.notes(side)?;
            let parents = graph.parents();
            for key in graph.line_order() {
                let answers = graph.moves(&key);
                if chess::turn_of(&key) != side || answers.is_empty() {
                    continue;
                }
                let card = cards.get(&key);
                match card {
                    Some(c) if c.due >= day_end => continue,
                    None if new_left == 0 => continue,
                    None => new_left -= 1,
                    _ => {}
                }
                let pos = chess::from_key(&key)?;
                let (mut line, mut path, mut k) = (Vec::new(), Vec::new(), key.as_str());
                while let Some((from, e)) = parents.get(k) {
                    line.push(e.san.clone());
                    path.push(e.uci.clone());
                    k = from;
                }
                line.reverse();
                path.reverse();
                let log = fsrs.repeat(card.cloned().unwrap_or_else(|| new_card(now)), now);
                let out = QueueCard {
                    side,
                    previous_key: parents.get(key.as_str()).map(|p| p.0.to_string()),
                    last_move: path.last().cloned(),
                    check: pos.is_check(),
                    line,
                    path,
                    dests: chess::dests(&pos),
                    answers: answers
                        .iter()
                        .map(|e| Answer {
                            uci: e.uci.clone(),
                            san: e.san.clone(),
                            key: e.to_key.clone(),
                        })
                        .collect(),
                    intervals: [Rating::Again, Rating::Hard, Rating::Good, Rating::Easy]
                        .map(|r| log[&r].card.scheduled_days),
                    is_new: card.is_none(),
                    version: card.map_or(0, version),
                    note: notes.get(&key).cloned().unwrap_or_default(),
                    key,
                };
                match card {
                    Some(c) => due.push((c.due, out)),
                    None => fresh.push(out),
                }
            }
        }
        due.sort_by_key(|(d, _)| *d);
        Ok(Queue { cards: due.into_iter().map(|(_, c)| c).chain(fresh).collect() })
    }

    /// Enregistre une réponse. `recorded` vaut faux si elle avait déjà été
    /// reçue, ou si la carte a été révisée entre-temps sur un autre appareil.
    pub fn review(&mut self, r: &Review, now: DateTime<Utc>) -> Result<ReviewResult> {
        let rating = match r.rating {
            1 => Rating::Again,
            2 => Rating::Hard,
            3 => Rating::Good,
            4 => Rating::Easy,
            n => bail!("note inconnue : {n}"),
        };
        if chess::turn_of(&r.key) != r.side || self.graph(r.side)?.moves(&r.key).is_empty() {
            bail!("cette position n'est plus dans le répertoire");
        }
        let card = self.card(r.side, &r.key)?;
        if card.as_ref().map_or(0, version) != r.version {
            return Ok(ReviewResult { recorded: false });
        }
        let was_new = card.is_none();
        let next = scheduler().next(card.unwrap_or_else(|| new_card(now)), now, rating).card;
        let tx = self.db.transaction()?;
        let fresh = tx.execute(
            "INSERT OR IGNORE INTO reviews (id, side, key, at, rating, played, was_new)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![r.id, r.side.as_str(), r.key, now.timestamp_millis(), r.rating, r.played, was_new],
        )?;
        if fresh == 0 {
            return Ok(ReviewResult { recorded: false });
        }
        tx.execute(
            "INSERT OR REPLACE INTO cards (side, key, data) VALUES (?1, ?2, ?3)",
            params![r.side.as_str(), r.key, serde_json::to_string(&next)?],
        )?;
        tx.commit()?;
        Ok(ReviewResult { recorded: true })
    }

    pub fn stats(&self, now: DateTime<Utc>) -> Result<Stats> {
        let today = day_start(now);
        let day_end = today + Duration::days(1);
        let mut left = self.new_left(now)?;
        let mut next_due = None;
        let mut sides = Vec::new();
        for side in Side::BOTH {
            let graph = self.graph(side)?;
            let cards = self.cards(side)?;
            let (mut positions, mut learned, mut due) = (0, 0, 0);
            for k in graph.own_positions(side) {
                positions += 1;
                if let Some(c) = cards.get(k) {
                    learned += 1;
                    due += usize::from(c.due < day_end);
                    next_due = Some(next_due.map_or(c.due, |d: DateTime<Utc>| d.min(c.due)));
                }
            }
            let new_today = left.min(positions - learned);
            left -= new_today;
            sides.push(SideStats { side, positions, learned, due, new_today });
        }
        let reviewed_today = self.db.query_row(
            "SELECT COUNT(*) FROM reviews WHERE at >= ?1",
            [today.timestamp_millis()],
            |r| r.get(0),
        )?;
        let retention = self.db.query_row(
            "SELECT AVG(rating > 1) FROM reviews WHERE was_new = 0 AND at >= ?1",
            [(now - Duration::days(30)).timestamp_millis()],
            |r| r.get(0),
        )?;
        Ok(Stats { sides, reviewed_today, retention, next_due, new_per_day: self.new_per_day()? })
    }
}

fn load_graph(db: &Connection, side: Side) -> Result<Graph> {
    let mut q = db.prepare("SELECT from_key, uci, san, to_key FROM moves WHERE side = ?1 ORDER BY id")?;
    let mut rows = q.query([side.as_str()])?;
    let mut g = Graph::default();
    while let Some(r) = rows.next()? {
        let e = Edge { uci: r.get(1)?, san: r.get(2)?, to_key: r.get(3)? };
        g.0.entry(r.get(0)?).or_default().push(e);
    }
    Ok(g)
}

fn insert_moves(db: &Connection, side: Side, moves: &[Played]) -> Result<usize> {
    let mut q = db.prepare(
        "INSERT OR IGNORE INTO moves (side, from_key, uci, san, to_key) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    let mut n = 0;
    for m in moves {
        n += q.execute([side.as_str(), &m.from_key, &m.uci, &m.san, &m.to_key])?;
    }
    Ok(n)
}

fn replay(moves: &[String]) -> Result<(Chess, Vec<Played>)> {
    let mut pos = Chess::default();
    let mut out = Vec::new();
    for uci in moves {
        let m = chess::parse_uci(&pos, uci)?;
        out.push(chess::play(&mut pos, m));
    }
    Ok((pos, out))
}

fn ambiguous(g: &Graph, side: Side) -> usize {
    g.own_positions(side).filter(|k| g.moves(k).len() > 1).count()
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
    FSRS::new(Parameters { enable_short_term: false, ..Parameters::default() })
}

/// La journée commence à 4 h, heure locale, comme dans Anki.
fn day_start(now: DateTime<Utc>) -> DateTime<Utc> {
    let four = NaiveTime::from_hms_opt(4, 0, 0).unwrap();
    let day = (now.with_timezone(&Local) - Duration::hours(4)).date_naive();
    Local
        .from_local_datetime(&day.and_time(four))
        .earliest()
        .map_or(now, |d| d.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(s: &mut Store, side: Side, line: &str) -> usize {
        let l: Vec<String> = line.split(' ').map(Into::into).collect();
        s.add_line(side, &l).unwrap()
    }

    fn answer(s: &mut Store, id: &str, c: &QueueCard, rating: u8, now: DateTime<Utc>) -> bool {
        let r = Review {
            id: id.into(),
            side: c.side,
            key: c.key.clone(),
            rating,
            played: c.answers[0].uci.clone(),
            version: c.version,
        };
        s.review(&r, now).unwrap().recorded
    }

    fn edges(s: &Store, side: Side) -> HashSet<(String, String)> {
        let g = s.graph(side).unwrap();
        g.0.iter().flat_map(|(k, v)| v.iter().map(|e| (k.clone(), e.uci.clone()))).collect()
    }

    #[test]
    fn transpositions_share_one_position() {
        let mut s = Store::memory();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3 g8f6 c1g5");
        // Même position par l'ordre anglais : seul le chemin s'ajoute.
        assert_eq!(add(&mut s, Side::White, "c2c4 e7e6 d2d4 d7d5 b1c3 g8f6 c1g5"), 4);
        let v = s.line(Side::White, &["c2c4", "e7e6", "d2d4", "d7d5"].map(String::from)).unwrap();
        assert_eq!(v.moves[0].san, "Nc3");
    }

    #[test]
    fn delete_keeps_what_a_transposition_still_reaches() {
        let mut s = Store::memory();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3");
        add(&mut s, Side::White, "c2c4 e7e6 d2d4 d7d5 b1c3");
        let start = chess::start_key();
        assert_eq!(s.delete_move(Side::White, &start, "c2c4", true).unwrap(), 4);
        assert_eq!(edges(&s, Side::White).len(), 9);
        assert_eq!(s.delete_move(Side::White, &start, "c2c4", false).unwrap(), 4);
        assert_eq!(edges(&s, Side::White).len(), 5);
        assert_eq!(s.delete_move(Side::White, &start, "d2d4", false).unwrap(), 5);
    }

    #[test]
    fn only_own_moves_become_cards() {
        let mut s = Store::memory();
        add(&mut s, Side::Black, "e2e4 c7c6 d2d4 d7d5 b1c3");
        let q = s.queue(&Side::BOTH, Utc::now()).unwrap();
        let sans: Vec<_> = q.cards.iter().map(|c| c.answers[0].san.as_str()).collect();
        assert_eq!(sans, ["c6", "d5"]);
        assert_eq!(q.cards[1].line, ["e4", "c6", "d4"]);
        assert_eq!(q.cards[1].last_move.as_deref(), Some("d2d4"));
    }

    #[test]
    fn review_schedules_and_ignores_duplicates() {
        let mut s = Store::memory();
        add(&mut s, Side::White, "e2e4");
        let now = Utc::now();
        let c = s.queue(&[Side::White], now).unwrap().cards.remove(0);
        assert!(c.is_new && c.intervals[0] >= 1);
        assert!(c.intervals.is_sorted(), "{:?}", c.intervals);
        assert!(answer(&mut s, "a", &c, 3, now));
        assert!(!answer(&mut s, "a", &c, 3, now), "renvoi réseau");
        assert!(!answer(&mut s, "b", &c, 1, now), "autre appareil, carte périmée");
        assert!(s.queue(&[Side::White], now).unwrap().cards.is_empty());

        let later = now + Duration::days(c.intervals[2]);
        let c2 = s.queue(&[Side::White], later).unwrap().cards.remove(0);
        assert!(!c2.is_new && c2.intervals[2] > c.intervals[2]);
        assert_eq!(s.stats(now).unwrap().reviewed_today, 1);
    }

    #[test]
    fn new_cards_respect_the_daily_limit() {
        let mut s = Store::memory();
        add(&mut s, Side::White, "d2d4 d7d5 c2c4 e7e6 b1c3 g8f6 c1g5");
        s.set_new_per_day(2).unwrap();
        let now = Utc::now();
        let q = s.queue(&Side::BOTH, now).unwrap().cards;
        assert_eq!(q.len(), 2);
        answer(&mut s, "a", &q[0], 3, now);
        assert_eq!(s.queue(&Side::BOTH, now).unwrap().cards.len(), 1);
        assert_eq!(s.stats(now).unwrap().sides[0].new_today, 1);
        let tomorrow = now + Duration::days(1);
        assert_eq!(s.queue(&Side::BOTH, tomorrow).unwrap().cards.len(), 2);
    }

    #[test]
    fn deleting_your_move_resets_the_card() {
        let mut s = Store::memory();
        add(&mut s, Side::White, "e2e4");
        let now = Utc::now();
        let c = s.queue(&[Side::White], now).unwrap().cards.remove(0);
        answer(&mut s, "a", &c, 4, now);
        s.delete_move(Side::White, &c.key, "e2e4", false).unwrap();
        add(&mut s, Side::White, "d2d4");
        assert!(s.queue(&[Side::White], now).unwrap().cards[0].is_new);
    }

    #[test]
    fn castling_and_promotion_round_trip() {
        let mut s = Store::memory();
        add(&mut s, Side::White, "e2e4 e7e5 g1f3 b8c6 f1c4 f8c5 e1g1");
        // Le roque « roi prend tour » doit donner le même coup.
        assert_eq!(add(&mut s, Side::White, "e2e4 e7e5 g1f3 b8c6 f1c4 f8c5 e1h1"), 0);
        add(&mut s, Side::White, "a2a4 b7b5 a4b5 a7a6 b5a6 c8b7 a6b7 h7h6 b7a8n");
        let mut v = s.line(Side::White, &["a2a4", "b7b5"].map(String::from)).unwrap();
        v.dests.get_mut("a4").unwrap().sort();
        assert_eq!(v.dests["a4"], ["a5", "b5"]);
    }

    #[test]
    fn export_then_import_restores_everything() {
        let mut s = Store::memory();
        let pgn = "1. d4 {Gambit dame} d5 (1... Nf6 2. c4 e6 3. Nc3 Bb4 (3... d5 4. Bg5)) \
                   2. c4 e6 (2... c6 {Slave} 3. Nf3) (2... dxc4 3. e4) 3. Nc3 Nf6 4. Bg5 Be7 *\n\n\
                   1. c4 e6 2. d4 d5 *";
        let r = s.import(Side::White, pgn, 80).unwrap();
        assert_eq!((r.games, r.errors), (2, 0));
        let text = s.export(Side::White).unwrap();
        let mut t = Store::memory();
        let r2 = t.import(Side::White, &text, 200).unwrap();
        assert_eq!(r2.errors, 0, "{text}");
        assert_eq!(edges(&s, Side::White), edges(&t, Side::White), "{text}");
        assert_eq!(s.notes(Side::White).unwrap(), t.notes(Side::White).unwrap());
        assert_eq!(t.import(Side::White, &text, 200).unwrap().added, 0);
    }

    #[test]
    fn backup_is_readable_and_rotates() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::memory();
        add(&mut s, Side::White, "e2e4");
        for d in 1..=5 {
            std::fs::write(dir.path().join(format!("tabia-2020-01-0{d}.db")), "").unwrap();
        }
        s.backup(dir.path(), 3).unwrap();
        s.backup(dir.path(), 3).unwrap();
        let mut files: Vec<_> =
            std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().path()).collect();
        files.sort();
        assert_eq!(files.len(), 3);
        assert_eq!(edges(&Store::open(&files[2]).unwrap(), Side::White).len(), 1);
    }
}
