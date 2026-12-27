//! Import et export PGN. L'import parcourt toutes les parties et variantes.

use std::{
    collections::{HashMap, HashSet},
    io::Cursor,
    ops::ControlFlow,
};

use anyhow::Result;
use pgn_reader::{RawComment, RawTag, Reader, SanPlus, Skip, Visitor};
use shakmaty::Chess;

use crate::{
    chess::{self, Played},
    store::Graph,
};

#[derive(Default)]
pub struct Parsed {
    pub moves: Vec<Played>,
    pub notes: Vec<(String, String)>,
    pub games: usize,
    /// Parties ignorées car elles ne partent pas de la position initiale.
    pub skipped_games: usize,
    /// Lignes interrompues sur un coup illégal ou illisible.
    pub errors: usize,
    /// Lignes coupées par la profondeur maximale.
    pub truncated: usize,
}

struct Frame {
    cur: Chess,
    prev: Chess,
    ply: usize,
    /// Nombre de coups ignorés depuis l'interruption de la ligne (0 = active).
    dead: usize,
}

struct Importer {
    out: Parsed,
    seen: HashSet<(String, String)>,
    max_ply: usize,
}

impl Visitor for Importer {
    type Tags = bool;
    type Movetext = Vec<Frame>;
    type Output = ();

    fn begin_tags(&mut self) -> ControlFlow<(), bool> {
        ControlFlow::Continue(true)
    }

    fn tag(&mut self, ok: &mut bool, name: &[u8], value: RawTag<'_>) -> ControlFlow<()> {
        if name.eq_ignore_ascii_case(b"FEN") {
            let fen = value.decode_utf8_lossy();
            let four: Vec<&str> = fen.split_whitespace().take(4).collect();
            *ok &= four.join(" ") == chess::start_key();
        } else if name.eq_ignore_ascii_case(b"Variant") {
            let v = value.decode_utf8_lossy().to_lowercase();
            *ok &= matches!(v.as_str(), "standard" | "chess" | "from position");
        }
        ControlFlow::Continue(())
    }

    fn begin_movetext(&mut self, ok: bool) -> ControlFlow<(), Vec<Frame>> {
        if !ok {
            self.out.skipped_games += 1;
            return ControlFlow::Break(());
        }
        self.out.games += 1;
        let start = Chess::default();
        ControlFlow::Continue(vec![Frame { cur: start.clone(), prev: start, ply: 0, dead: 0 }])
    }

    fn san(&mut self, stack: &mut Vec<Frame>, san: SanPlus) -> ControlFlow<()> {
        let f = stack.last_mut().expect("la pile garde toujours la ligne principale");
        if f.dead > 0 {
            f.dead += 1;
        } else if f.ply >= self.max_ply {
            self.out.truncated += 1;
            f.dead = 1;
        } else if let Ok(m) = san.san.to_move(&f.cur) {
            f.prev = f.cur.clone();
            let played = chess::play(&mut f.cur, m);
            f.ply += 1;
            if self.seen.insert((played.from_key.clone(), played.uci.clone())) {
                self.out.moves.push(played);
            }
        } else {
            self.out.errors += 1;
            f.dead = 1;
        }
        ControlFlow::Continue(())
    }

    fn comment(&mut self, stack: &mut Vec<Frame>, c: RawComment<'_>) -> ControlFlow<()> {
        let f = stack.last().expect("pile non vide");
        if f.dead == 0 {
            let text = clean_comment(&String::from_utf8_lossy(c.as_bytes()));
            if !text.is_empty() {
                self.out.notes.push((chess::key(&f.cur), text));
            }
        }
        ControlFlow::Continue(())
    }

    fn begin_variation(&mut self, stack: &mut Vec<Frame>) -> ControlFlow<(), Skip> {
        // Une variante remplace le dernier coup lu, donc repart de la position d'avant.
        let f = stack.last().expect("pile non vide");
        let (cur, ply, dead) = match f.dead {
            0 => (f.prev.clone(), f.ply.saturating_sub(1), 0),
            1 => (f.cur.clone(), f.ply, 0), // variante du coup refusé lui-même
            _ => (f.cur.clone(), f.ply, 1),
        };
        stack.push(Frame { prev: cur.clone(), cur, ply, dead });
        ControlFlow::Continue(Skip(dead > 0))
    }

    fn end_variation(&mut self, stack: &mut Vec<Frame>) -> ControlFlow<()> {
        if stack.len() > 1 {
            stack.pop();
        }
        ControlFlow::Continue(())
    }

    fn end_game(&mut self, _: Vec<Frame>) {}
}

/// Retire les annotations machine du type `[%eval 0.3]` ou `[%cal Gd2d4]`.
fn clean_comment(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(i) = rest.find("[%") {
        out.push_str(&rest[..i]);
        rest = match rest[i..].find(']') {
            Some(j) => &rest[i + j + 1..],
            None => "",
        };
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn parse(pgn: &str, max_ply: usize) -> Result<Parsed> {
    let mut v = Importer { out: Parsed::default(), seen: HashSet::new(), max_ply };
    let mut reader = Reader::build(Cursor::new(pgn.trim_start_matches('\u{feff}').as_bytes()))
        .set_supported_comment_length(64 * 1024)
        .finish();
    reader.visit_all_games(&mut v)?;
    Ok(v.out)
}

/// Écrit tout le répertoire comme une seule partie à variantes. Une position
/// atteinte par plusieurs ordres de coups n'est développée qu'une fois.
pub fn export(graph: &Graph, notes: &HashMap<String, String>, title: &str) -> String {
    let mut w = Writer { graph, notes, done: HashSet::new(), tokens: Vec::new() };
    w.comment(&chess::start_key());
    w.node(&chess::start_key(), 0, true);
    w.tokens.push("*".into());

    let mut body = String::new();
    let mut col = 0;
    for t in &w.tokens {
        let n = t.chars().count();
        if col > 0 && col + 1 + n > 80 {
            body.push('\n');
            col = 0;
        } else if col > 0 {
            body.push(' ');
            col += 1;
        }
        body.push_str(t);
        col += n;
    }
    format!("[Event \"{title}\"]\n[Site \"tabia\"]\n[Result \"*\"]\n\n{body}\n")
}

struct Writer<'a> {
    graph: &'a Graph,
    notes: &'a HashMap<String, String>,
    done: HashSet<String>,
    tokens: Vec<String>,
}

impl Writer<'_> {
    fn comment(&mut self, key: &str) -> bool {
        let Some(n) = self.notes.get(key).filter(|_| !self.done.contains(key)) else {
            return false;
        };
        self.tokens.push(format!("{{ {} }}", n.replace('}', ")").replace('\n', " ")));
        true
    }

    fn mv(&mut self, san: &str, ply: usize, number: bool) {
        let n = ply / 2 + 1;
        if ply.is_multiple_of(2) {
            self.tokens.push(format!("{n}. {san}"));
        } else if number {
            self.tokens.push(format!("{n}... {san}"));
        } else {
            self.tokens.push(san.to_string());
        }
    }

    fn node(&mut self, key: &str, ply: usize, number: bool) {
        if !self.done.insert(key.to_string()) {
            return;
        }
        let graph = self.graph;
        let Some((main, others)) = graph.moves(key).split_first() else { return };
        self.mv(&main.san, ply, number);
        let mut number = self.comment(&main.to_key);
        for e in others {
            self.tokens.push("(".into());
            self.mv(&e.san, ply, true);
            let c = self.comment(&e.to_key);
            self.node(&e.to_key, ply + 1, c);
            self.tokens.push(")".into());
            number = true;
        }
        self.node(&main.to_key, ply + 1, number);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sans(p: &Parsed) -> Vec<&str> {
        p.moves.iter().map(|m| m.san.as_str()).collect()
    }

    #[test]
    fn reads_nested_variations_and_comments() {
        let p = parse(
            "1. d4 { Gambit [%eval 0.2] dame } d5 (1... Nf6 2. c4 (2. Nf3)) 2. c4 e6 *",
            100,
        )
        .unwrap();
        assert_eq!(sans(&p), ["d4", "d5", "Nf6", "c4", "Nf3", "c4", "e6"]);
        assert_eq!(p.notes[0].1, "Gambit dame");
        assert_eq!(p.errors, 0);
    }

    #[test]
    fn illegal_move_only_stops_its_own_line() {
        let p = parse("1. e4 e5 2. Ke3 (2. Nf3 Nc6) 2... d6 (2... d5) *\n\n1. c4 *", 100).unwrap();
        assert_eq!(sans(&p), ["e4", "e5", "Nf3", "Nc6", "c4"]);
        assert_eq!((p.errors, p.games), (1, 2));
    }

    #[test]
    fn skips_custom_positions_and_cuts_depth() {
        let p = parse(
            "[FEN \"8/8/8/8/8/4k3/8/4K2R w K - 0 1\"]\n\n1. O-O *\n\n[Event \"x\"]\n\n1. e4 e5 2. Nf3 *",
            2,
        )
        .unwrap();
        assert_eq!(sans(&p), ["e4", "e5"]);
        assert_eq!((p.skipped_games, p.truncated), (1, 1));
    }
}
