import init, { Tabia } from './core/tabia';
import wasmUrl from './core/tabia_bg.wasm?url';
import * as store from './storage';

export type Side = 'white' | 'black';

export interface Line {
  nodes: { uci: string; san: string; key: string; saved: boolean }[];
  key: string;
  turn: Side;
  check: boolean;
  dests: Record<string, string[]>;
  moves: { uci: string; san: string; cards: number }[];
  note: string;
  due: number | null;
  /** Ligne connue qui mène à la même position, en [coup, notation]. */
  transposes: [string, string][] | null;
}

/** Par lignes, ou une position à la fois. */
export type Mode = 'lines' | 'positions';

export interface TrainCard {
  kind: 'new' | 'due' | 'known' | 'locked';
  check: boolean;
  dests: Record<string, string[]>;
  answers: { uci: string; san: string; key: string }[];
  version: number;
  note: string;
}

export interface TrainLine {
  side: Side;
  /** Rien n'est demandé avant ce demi-coup. */
  from: number;
  steps: { key: string; uci: string; san: string; to_key: string }[];
}

export interface Training {
  lines: TrainLine[];
  cards: Record<string, TrainCard>;
}

/** Une réponse à noter. */
export interface Answered {
  side: Side;
  key: string;
  version: number;
  played: string;
}

export interface Stats {
  sides: { side: Side; positions: number; learned: number; due: number; new_today: number }[];
  reviewed_today: number;
  retention: number | null;
  next_due: number | null;
  new_per_day: number;
}

export interface ImportReport {
  added: number;
  known: number;
  games: number;
  skipped_games: number;
  errors: number;
  truncated: number;
  ambiguous: number;
}

/** `unfinished` : ligne enregistrée qui s'arrête sur un coup adverse. */
export interface Gap { path: string[]; line: string[]; chance: number; unfinished: boolean }

export interface Gaps {
  gaps: Gap[];
  /** Autres lignes à terminer. Fréquence 0 : inconnue. */
  unfinished: Gap[];
  next: string | null;
  explored: number;
}

export type NextGap = 'nothing' | { need: string } | { found: { path: string[]; key: string; chance: number; unfinished: boolean } };

export type Odds = 'unknown' | { need: string } | { known: { chance: number; at_most: boolean; crossed: number | null } };

export interface PositionStats {
  key: string;
  total: number;
  moves: [string, number][];
}

export interface CoreFile {
  path: string;
  text: string;
}

let core: Tabia;

/** La journée commence à 4 h, heure locale, comme dans Anki. */
function clock() {
  const d = new Date();
  const start = new Date(d.getFullYear(), d.getMonth(), d.getDate() - (d.getHours() < 4 ? 1 : 0), 4);
  const end = new Date(start.getFullYear(), start.getMonth(), start.getDate() + 1, 4);
  return { now: d.getTime(), day_start: start.getTime(), day_end: end.getTime() };
}

function call<T>(request: { do: string } & Record<string, unknown>): T {
  return JSON.parse(core.call(JSON.stringify(request), JSON.stringify(clock()))) as T;
}

const newId = () =>
  Array.from(crypto.getRandomValues(new Uint8Array(9)), (b) => b.toString(36).padStart(2, '0')).join('');

/** Appelé après chaque modification faite sur cet appareil. */
let changed: () => void = () => {};
export const onChange = (f: () => void) => (changed = f);

export async function start() {
  await init({ module_or_path: wasmUrl });
  core = new Tabia();
  await reload();
}

/** Reprend ce qu'un autre onglet a pu enregistrer. Renvoie vrai si l'état a changé. */
export async function reload(): Promise<boolean> {
  const files = await store.readFiles();
  const news = mergeFiles(files);
  call<CoreFile[]>({ do: 'take_dirty' }); // tout vient du stockage : rien à réécrire
  return news;
}

export const mergeFiles = (files: CoreFile[]) =>
  call<boolean>({ do: 'merge', files: files.map((f) => [f.path, f.text]) });
export const allFiles = () => call<CoreFile[]>({ do: 'files' });

/** Écrit sur l'appareil ce qui a changé, en gardant le travail d'un autre onglet. */
export async function persist() {
  const dirty = call<CoreFile[]>({ do: 'take_dirty' });
  if (dirty.length) await store.writeFiles(dirty, (theirs) => {
    mergeFiles(theirs);
    call({ do: 'take_dirty' });
    const paths = new Set(dirty.map((f) => f.path));
    return allFiles().filter((f) => paths.has(f.path));
  });
}

async function change<T>(request: { do: string } & Record<string, unknown>): Promise<T> {
  const result = call<T>(request);
  await persist();
  changed();
  return result;
}

export const api = {
  stats: async () => call<Stats>({ do: 'stats' }),
  setNewPerDay: (n: number) => change<null>({ do: 'set_new_per_day', n }),
  line: async (side: Side, moves: string[]) => call<Line>({ do: 'line', side, moves }),
  addLine: (side: Side, moves: string[]) => change<number>({ do: 'add_line', side, moves }),
  countDelete: async (side: Side, key: string, uci: string) => call<number>({ do: 'count_delete', side, key, uci }),
  deleteMove: (side: Side, key: string, uci: string) =>
    change<number>({ do: 'delete_move', side, key, uci, id: newId() }),
  setNote: (side: Side, key: string, text: string) => change<null>({ do: 'set_note', side, key, text }),
  review: async (side: Side | undefined, mode: Mode) => call<Training>({ do: 'review', side: side ?? null, mode }),
  drill: async (side: Side, moves: string[], mode: Mode) => call<Training>({ do: 'drill', side, moves, mode }),
  /** Renvoie la nouvelle version de la carte, ou null si elle a changé entre-temps. */
  answer: (a: Answered, rating: number) => change<number | null>({ do: 'answer', id: newId(), rating, ...a }),
  import: (side: Side, pgn: string, max_moves: number) =>
    change<ImportReport>({ do: 'import', side, pgn, max_moves }),
  addPositionStats: (stats: PositionStats[], reset: boolean) => call<null>({ do: 'add_position_stats', stats, reset }),
  gaps: (side: Side, one_in: number) => call<Gaps>({ do: 'gaps', side, one_in }),
  nextGap: (side: Side, moves: string[], one_in: number, skip: string[], offline: boolean) =>
    call<NextGap>({ do: 'next_gap', side, moves, one_in, skip, offline }),
  odds: (side: Side, moves: string[], one_in: number) => call<Odds>({ do: 'odds', side, moves, one_in }),
  sans: (key: string, moves: string[]) => call<string[]>({ do: 'sans', key, moves }),
  export: async (side: Side) => call<string>({ do: 'export', side }),
};
