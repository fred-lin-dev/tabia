// Statistiques d'ouvertures de Lichess. L'API demande d'être connecté : on
// utilise OAuth avec PKCE, sans aucune permission sur le compte.
import type { PositionStats } from './api';

const TOKEN = 'tabia.lichess';
const LOGIN = 'tabia.lichess.login';
const MAX_AGE = 90 * 86_400_000;

const redirectUri = () => location.origin + location.pathname;
const clientId = () => location.host + location.pathname;

export const connected = () => localStorage.getItem(TOKEN) !== null;

export class LoginNeeded extends Error {}
export class TooFast extends Error {}

function base64url(b: Uint8Array) {
  return btoa(String.fromCharCode(...b)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}
const random = () => base64url(crypto.getRandomValues(new Uint8Array(48)));

export async function login() {
  const verifier = random();
  const state = random();
  localStorage.setItem(LOGIN, JSON.stringify({ verifier, state, back: location.hash }));
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(verifier));
  location.assign(`https://lichess.org/oauth?${new URLSearchParams({
    response_type: 'code',
    client_id: clientId(),
    redirect_uri: redirectUri(),
    code_challenge_method: 'S256',
    code_challenge: base64url(new Uint8Array(digest)),
    state,
  })}`);
}

/** Au retour de Lichess, échange le code reçu dans l'adresse contre une clé. */
export async function finishLogin() {
  const q = new URLSearchParams(location.search);
  if (!q.has('state')) return;
  const saved = JSON.parse(localStorage.getItem(LOGIN) ?? 'null') as { verifier: string; state: string; back: string } | null;
  localStorage.removeItem(LOGIN);
  history.replaceState(null, '', location.pathname + (saved?.back ?? '#/trous/white'));
  if (!saved || q.get('state') !== saved.state) throw new Error('Connexion à Lichess interrompue, réessaie.');
  const code = q.get('code');
  if (!code) throw new Error('Connexion à Lichess annulée.');
  let res: Response;
  try {
    res = await fetch('https://lichess.org/api/token', {
      method: 'POST',
      body: new URLSearchParams({
        grant_type: 'authorization_code',
        code,
        code_verifier: saved.verifier,
        redirect_uri: redirectUri(),
        client_id: clientId(),
      }),
    });
  } catch {
    throw new Error('Lichess est injoignable, réessaie.');
  }
  if (!res.ok) throw new Error('Lichess a refusé la connexion, réessaie.');
  localStorage.setItem(TOKEN, ((await res.json()) as { access_token: string }).access_token);
}

export function logout() {
  const token = localStorage.getItem(TOKEN);
  localStorage.removeItem(TOKEN);
  // Révoque aussi la clé côté Lichess ; hors connexion, tant pis.
  fetch('https://lichess.org/api/token', { method: 'DELETE', headers: { authorization: `Bearer ${token}` } }).catch(() => {});
}

export const LEVELS = [
  { id: '0', name: 'Moins de 1200', ratings: '0,1000' },
  { id: '1200', name: '1200 à 1600', ratings: '1200,1400' },
  { id: '1600', name: '1600 à 2000', ratings: '1600,1800' },
  { id: '2000', name: '2000 et plus', ratings: '2000,2200,2500' },
  { id: 'masters', name: 'Parties de maîtres', ratings: '' },
];

let last: Promise<unknown> = Promise.resolve();

/** Une seule requête à la fois, comme Lichess le demande. */
export function fetchStats(level: string, key: string): Promise<PositionStats> {
  const mine = last.then(() => request(level, key));
  last = mine.catch(() => {});
  return mine;
}

async function request(level: string, key: string): Promise<PositionStats> {
  const l = LEVELS.find((x) => x.id === level)!;
  const q = new URLSearchParams({ fen: `${key} 0 1`, moves: '30', topGames: '0' });
  if (l.ratings) {
    q.set('variant', 'standard');
    q.set('speeds', 'blitz,rapid,classical');
    q.set('ratings', l.ratings);
    q.set('recentGames', '0');
  }
  let res: Response;
  try {
    res = await fetch(`https://explorer.lichess.org/${l.ratings ? 'lichess' : 'masters'}?${q}`, {
      headers: { authorization: `Bearer ${localStorage.getItem(TOKEN)}` },
      signal: AbortSignal.timeout(30_000),
    });
  } catch {
    throw new Error('Lichess est injoignable. Vérifie ta connexion.');
  }
  if (res.status === 401) {
    localStorage.removeItem(TOKEN);
    throw new LoginNeeded('La connexion à Lichess a expiré.');
  }
  if (res.status === 429) throw new TooFast();
  if (!res.ok) throw new Error(`Lichess a répondu par une erreur (${res.status}). Réessaie plus tard.`);
  type Count = { white: number; draws: number; black: number };
  const d = (await res.json()) as Count & { moves: (Count & { uci: string })[] };
  const games = (c: Count) => c.white + c.draws + c.black;
  const stats: PositionStats = { key, total: games(d), moves: d.moves.map((m) => [m.uci, games(m)]) };
  await remember(level, stats).catch(() => {}); // le cache n'est qu'un confort
  return stats;
}

// Cache dans une base séparée : pas de migration de celle du répertoire.
let db: Promise<IDBDatabase> | null = null;
function open() {
  db ??= new Promise((resolve, reject) => {
    const r = indexedDB.open('tabia-stats', 1);
    r.onupgradeneeded = () => r.result.createObjectStore('positions');
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
  return db;
}

async function remember(level: string, s: PositionStats) {
  const box = (await open()).transaction('positions', 'readwrite').objectStore('positions');
  box.put({ ...s, at: Date.now() }, [level, s.key]);
}

export async function cachedStats(level: string): Promise<PositionStats[]> {
  const box = (await open()).transaction('positions').objectStore('positions');
  const range = IDBKeyRange.bound([level], [level, []]);
  return new Promise((resolve, reject) => {
    const r = box.getAll(range);
    r.onsuccess = () => {
      const fresh = (r.result as (PositionStats & { at: number })[]).filter((s) => s.at > Date.now() - MAX_AGE);
      resolve(fresh.map(({ key, total, moves }) => ({ key, total, moves })));
    };
    r.onerror = () => reject(r.error);
  });
}
