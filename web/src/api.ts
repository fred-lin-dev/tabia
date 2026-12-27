export type Side = 'white' | 'black';

export interface Line {
  nodes: { uci: string; san: string; key: string; saved: boolean }[];
  key: string;
  turn: Side;
  check: boolean;
  dests: Record<string, string[]>;
  moves: { uci: string; san: string; cards: number }[];
  note: string;
  due: string | null;
}

export interface Card {
  side: Side;
  key: string;
  previous_key: string | null;
  last_move: string | null;
  check: boolean;
  line: string[];
  path: string[];
  dests: Record<string, string[]>;
  answers: { uci: string; san: string; key: string }[];
  intervals: [number, number, number, number];
  is_new: boolean;
  version: number;
  note: string;
}

export interface Stats {
  sides: { side: Side; positions: number; learned: number; due: number; new_today: number }[];
  reviewed_today: number;
  retention: number | null;
  next_due: string | null;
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

/** Le serveur n'a pas répondu, par opposition à une requête refusée. */
export class Unreachable extends Error {}

async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  let res: Response;
  try {
    res = await fetch(`/api/${path}`, {
      method,
      headers: body === undefined ? {} : { 'content-type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    throw new Unreachable('Ton PC ne répond pas. Vérifie que Tabia y est lancé.');
  }
  // Un relais (Tailscale) répond 502 à 504 quand le serveur derrière lui est arrêté.
  if (res.status >= 502 && res.status <= 504) {
    throw new Unreachable('Ton PC répond, mais Tabia n’y est pas lancé.');
  }
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error ?? `Erreur ${res.status}`);
  return data as T;
}

export const api = {
  stats: () => call<Stats>('GET', 'stats'),
  setNewPerDay: (n: number) => call('PUT', 'settings', { new_per_day: n }),
  line: (side: Side, moves: string[]) => call<Line>('GET', `line?side=${side}&moves=${moves.join(',')}`),
  addLine: (side: Side, moves: string[]) => call<{ added: number }>('POST', 'line', { side, moves }),
  deleteMove: (side: Side, key: string, uci: string, dry_run: boolean) =>
    call<{ removed: number }>('POST', 'move/delete', { side, key, uci, dry_run }),
  setNote: (side: Side, key: string, text: string) => call('PUT', 'note', { side, key, text }),
  queue: (side?: Side) => call<{ cards: Card[] }>('GET', side ? `queue?side=${side}` : 'queue'),
  import: (side: Side, pgn: string, max_moves: number) =>
    call<ImportReport>('POST', 'import', { side, pgn, max_moves }),
};

interface PendingReview {
  id: string;
  side: Side;
  key: string;
  rating: number;
  played: string;
  version: number;
}

const PENDING = 'tabia.pending';
const readPending = (): PendingReview[] => JSON.parse(localStorage.getItem(PENDING) ?? '[]');
const writePending = (p: PendingReview[]) => localStorage.setItem(PENDING, JSON.stringify(p));

/**
 * Les réponses passent par localStorage : une coupure réseau sur le téléphone
 * ne perd rien, et l'identifiant empêche de compter deux fois un renvoi.
 */
export function sendReview(card: Card, rating: number, played: string) {
  // randomUUID n'existe pas en HTTP simple sur le réseau local.
  const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('');
  writePending([...readPending(), { id, side: card.side, key: card.key, rating, played, version: card.version }]);
  return flushReviews();
}

let flushing: Promise<void> | null = null;

export function flushReviews(): Promise<void> {
  // Remise à zéro dans `finally` : toujours après l'affectation, même si la file est vide.
  flushing ??= flush().finally(() => (flushing = null));
  return flushing;
}

async function flush() {
  for (let p = readPending()[0]; p; p = readPending()[0]) {
    try {
      await call('POST', 'review', p);
    } catch (e) {
      if (e instanceof Unreachable) throw e;
      console.warn('Réponse refusée par le serveur', e);
    }
    const done = p.id;
    writePending(readPending().filter((r) => r.id !== done));
  }
}

export const pendingCount = () => readPending().length;
