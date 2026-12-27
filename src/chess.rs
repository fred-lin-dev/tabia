//! Petites aides autour de shakmaty : clés de position et vues pour l'interface.

use std::collections::BTreeMap;

use anyhow::{Context, Result, anyhow};
use shakmaty::{
    CastlingMode, Chess, Color, EnPassantMode, Move, Position, fen::Epd, san::SanPlus,
    uci::UciMove,
};

/// Identifie une position sans les compteurs de coups. La case de prise en
/// passant n'y figure que si la prise est réellement légale : deux ordres de
/// coups qui mènent à la même position donnent donc la même clé.
pub fn key(pos: &Chess) -> String {
    Epd::from_position(pos, EnPassantMode::Legal).to_string()
}

pub fn start_key() -> String {
    key(&Chess::default())
}

pub fn from_key(k: &str) -> Result<Chess> {
    k.parse::<Epd>()
        .context("position illisible")?
        .into_position(CastlingMode::Standard)
        .map_err(|e| anyhow!("position illégale : {e}"))
}

pub fn turn_of(key: &str) -> Side {
    if key.split(' ').nth(1) == Some("b") { Side::Black } else { Side::White }
}

pub fn parse_uci(pos: &Chess, uci: &str) -> Result<Move> {
    uci.parse::<UciMove>()
        .with_context(|| format!("coup illisible : {uci}"))?
        .to_move(pos)
        .map_err(|_| anyhow!("coup illégal : {uci}"))
}

pub struct Played {
    pub uci: String,
    pub san: String,
    pub from_key: String,
    pub to_key: String,
}

/// Joue `m` et renvoie le coup sous sa forme canonique (roque = e1g1).
pub fn play(pos: &mut Chess, m: Move) -> Played {
    let from_key = key(pos);
    let uci = m.to_uci(CastlingMode::Standard).to_string();
    let san = SanPlus::from_move_and_play_unchecked(pos, m).to_string();
    Played { uci, san, from_key, to_key: key(pos) }
}

/// Notation d'une suite de coups jouée depuis `key`.
pub fn sans(key: &str, moves: &[String]) -> Result<Vec<String>> {
    let mut pos = from_key(key)?;
    moves
        .iter()
        .map(|uci| {
            let m = parse_uci(&pos, uci)?;
            Ok(play(&mut pos, m).san)
        })
        .collect()
}

/// Cases d'arrivée légales par case de départ, au format attendu par chessground.
pub fn dests(pos: &Chess) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for m in pos.legal_moves() {
        if let UciMove::Normal { from, to, .. } = m.to_uci(CastlingMode::Standard) {
            let tos = out.entry(from.to_string()).or_default();
            let to = to.to_string();
            if !tos.contains(&to) {
                tos.push(to); // une promotion apparaît 4 fois, une par pièce
            }
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    White,
    Black,
}

impl Side {
    pub const BOTH: [Side; 2] = [Side::White, Side::Black];
}

impl From<Color> for Side {
    fn from(c: Color) -> Self {
        c.fold_wb(Side::White, Side::Black)
    }
}
