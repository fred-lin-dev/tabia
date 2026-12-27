// Stockfish dans un Worker. Un seul moteur pour toute l'application, chargé à
// la première demande. Le dossier porte la version : la copie hors ligne le
// garde tel quel d'une mise à jour de Tabia à l'autre.
import type { Side } from './api';

const URL = 'stockfish-19.0.2/stockfish-19-lite-single.js';
const DEPTH = 22;
const MAX_MS = 12_000;
export const LINES = 3;

export interface Suggestion {
  /** Du point de vue des Blancs, comme sur Lichess. En centièmes de pion, ou en coups avant mat. */
  score: { cp: number } | { mate: number };
  moves: string[];
}
export interface Analysis {
  depth: number;
  lines: Suggestion[];
  done: boolean;
}

interface Job {
  key: string;
  turn: Side;
  update: (a: Analysis) => void;
  fail: (message: string) => void;
}

let worker: Worker | null = null;
let ready = false;
let running: Job | null = null; // le moteur cherche encore, même après « stop »
let wanted: Job | null = null;
let found: Suggestion[] = [];
let depth = 0;

function boot() {
  worker = new Worker(URL);
  worker.onmessage = (e) => read(String(e.data));
  worker.onerror = () => {
    const job = wanted;
    worker?.terminate();
    [worker, ready, running, wanted] = [null, false, null, null];
    job?.fail('Stockfish n’a pas pu démarrer sur cet appareil.');
  };
  worker.postMessage('uci');
}

function read(text: string) {
  for (const line of text.split('\n')) {
    if (line.startsWith('uciok')) {
      worker!.postMessage(`setoption name MultiPV value ${LINES}`);
      worker!.postMessage('setoption name Hash value 32');
      worker!.postMessage('isready');
    } else if (line.startsWith('readyok')) {
      ready = true;
      next();
    } else if (line.startsWith('bestmove')) {
      const job = running;
      running = null;
      if (job && job === wanted) {
        wanted = null;
        job.update({ depth, lines: found.filter(Boolean), done: true });
      }
      next();
    } else if (line.startsWith('info') && running && running === wanted) {
      info(line, running);
    }
  }
}

function info(line: string, job: Job) {
  const m = /\bdepth (\d+) .*\bmultipv (\d+) .*\bscore (cp|mate) (-?\d+)( lowerbound| upperbound)?.* pv (.+)/.exec(line);
  if (!m || m[5]) return;
  const value = Number(m[4]) * (job.turn === 'white' ? 1 : -1);
  found[Number(m[2]) - 1] = {
    score: m[3] === 'cp' ? { cp: value } : { mate: value },
    moves: m[6].trim().split(/\s+/).slice(0, 8),
  };
  depth = Number(m[1]);
  job.update({ depth, lines: found.filter(Boolean), done: false });
}

function next() {
  if (!ready || running || !wanted) return;
  running = wanted;
  found = [];
  depth = 0;
  worker!.postMessage(`position fen ${running.key} 0 1`);
  worker!.postMessage(`go depth ${DEPTH} movetime ${MAX_MS}`);
}

/** Analyse une position et abandonne la précédente. */
export function analyse(job: Job) {
  wanted = job;
  if (!worker) boot();
  // Le moteur répond « bestmove » à « stop » : la suite démarre à ce moment-là.
  if (running) worker!.postMessage('stop');
  else next();
}

export function stop() {
  wanted = null;
  if (running) worker?.postMessage('stop');
}
