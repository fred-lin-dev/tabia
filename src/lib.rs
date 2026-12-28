//! Cœur de Tabia, compilé en WebAssembly. L'interface lui parle en JSON par
//! une seule fonction, ce qui évite de dupliquer les types dans le lien.

mod chess;
mod core;
mod pgn;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

use chess::Side;
use core::{Answered, Clock, Core, Mode, PositionStats};

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
enum Request {
    Stats,
    SetNewPerDay { n: usize },
    Line { side: Side, moves: Vec<String> },
    AddLine { side: Side, moves: Vec<String> },
    CountDelete { side: Side, key: String, uci: String },
    DeleteMove { side: Side, key: String, uci: String, id: String },
    SetNote { side: Side, key: String, text: String },
    Review { side: Option<Side>, mode: Mode },
    Drill { side: Side, moves: Vec<String>, mode: Mode },
    Answer(Answered),
    Import { side: Side, pgn: String, max_moves: usize },
    Export { side: Side },
    Sans { key: String, moves: Vec<String> },
    AddPositionStats { stats: Vec<PositionStats>, reset: bool },
    Gaps { side: Side, one_in: u32 },
    NextGap { side: Side, moves: Vec<String>, one_in: u32, skip: Vec<String>, offline: bool },
    Odds { side: Side, moves: Vec<String>, one_in: u32 },
    Files,
    TakeDirty,
    Merge { files: Vec<(String, String)> },
}

#[wasm_bindgen]
#[derive(Default)]
pub struct Tabia(Core);

#[wasm_bindgen]
impl Tabia {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Exécute une requête JSON. `clock` donne l'heure et la journée locales.
    pub fn call(&mut self, request: &str, clock: &str) -> Result<String, JsError> {
        self.run(request, clock).map_err(|e| JsError::new(&format!("{e:#}")))
    }
}

impl Tabia {
    fn run(&mut self, request: &str, clock: &str) -> Result<String> {
        let c = &mut self.0;
        let clock: Clock = serde_json::from_str(clock)?;
        let now = clock.now;
        match serde_json::from_str(request)? {
            Request::Stats => json(c.stats(clock)),
            Request::SetNewPerDay { n } => {
                c.set_new_per_day(n, now);
                json(())
            }
            Request::Line { side, moves } => json(c.line(side, &moves)?),
            Request::AddLine { side, moves } => json(c.add_line(side, &moves, now)?),
            Request::CountDelete { side, key, uci } => json(c.count_delete(side, &key, &uci)),
            Request::DeleteMove { side, key, uci, id } => {
                json(c.delete_move(side, &key, &uci, id, now))
            }
            Request::SetNote { side, key, text } => {
                c.set_note(side, &key, &text, now)?;
                json(())
            }
            Request::Drill { side, moves, mode } => json(c.drill(side, &moves, mode, clock)?),
            Request::Review { side, mode } => {
                json(c.review(&side.map_or(Side::BOTH.to_vec(), |s| vec![s]), mode, clock)?)
            }
            Request::Answer(a) => json(c.answer(a, now)?),
            Request::Import { side, pgn, max_moves } => {
                json(c.import(side, &pgn, max_moves.clamp(1, 200) * 2, now)?)
            }
            Request::Export { side } => json(c.export(side)),
            Request::Sans { key, moves } => json(chess::sans(&key, &moves)?),
            Request::AddPositionStats { stats, reset } => {
                c.add_position_stats(stats, reset)?;
                json(())
            }
            Request::Gaps { side, one_in } => json(c.gaps(side, one_in)),
            Request::NextGap { side, moves, one_in, skip, offline } => {
                json(c.next_gap(side, &moves, one_in, &skip, offline)?)
            }
            Request::Odds { side, moves, one_in } => json(c.odds(side, &moves, one_in)?),
            Request::Files => json(c.files()?),
            Request::TakeDirty => json(c.take_dirty()?),
            Request::Merge { files } => json(c.merge(&files)?),
        }
    }
}

fn json(v: impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(&v)?)
}
