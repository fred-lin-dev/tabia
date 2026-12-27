// Synchronisation par un dépôt GitHub privé.
//
// On fusionne les fichiers du dépôt dans l'état local, puis on envoie ceux qui
// diffèrent. Si un autre appareil a écrit entre-temps, GitHub refuse l'envoi
// et on recommence. La fusion elle-même est faite par le cœur Rust.
import { allFiles, mergeFiles, persist } from './api';

const API = 'https://api.github.com';
const CONFIG = 'tabia.sync';

export interface Config {
  repo: string;
  token: string;
  last?: number;
}

export type Status = { state: 'off' | 'idle' | 'busy' | 'offline' } | { state: 'error'; message: string };

let status: Status = { state: 'off' };
let listener: (s: Status, news: boolean) => void = () => {};
export const onStatus = (f: typeof listener) => (listener = f);
export const getStatus = () => status;

export const config = (): Config | null => JSON.parse(localStorage.getItem(CONFIG) ?? 'null');
const saveConfig = (c: Config) => localStorage.setItem(CONFIG, JSON.stringify(c));

function set(s: Status, news = false) {
  status = s;
  listener(s, news);
}

class Offline extends Error {}

async function github(c: Config, path: string, init: RequestInit = {}) {
  let res: Response;
  try {
    res = await fetch(`${API}/repos/${c.repo}${path}`, {
      cache: 'no-store',
      signal: AbortSignal.timeout(30_000),
      ...init,
      headers: {
        authorization: `Bearer ${c.token}`,
        accept: 'application/vnd.github+json',
        'x-github-api-version': '2022-11-28',
        ...init.headers,
      },
    });
  } catch {
    throw new Offline();
  }
  if (res.status === 401) throw new Error('GitHub refuse la clé : elle a expiré ou elle est mal copiée. Crée-en une nouvelle.');
  if (res.status === 403 || res.status === 429) {
    throw new Error('GitHub refuse l’accès. Vérifie que la clé a la permission « Contents : Read and write ».');
  }
  if (res.status >= 500) throw new Offline();
  return res;
}

/** Empreinte git d'un fichier : permet de comparer sans le télécharger. */
async function gitSha(text: string) {
  const body = new TextEncoder().encode(text);
  const head = new TextEncoder().encode(`blob ${body.length}\0`);
  const all = new Uint8Array(head.length + body.length);
  all.set(head);
  all.set(body, head.length);
  const hash = await crypto.subtle.digest('SHA-1', all);
  return Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, '0')).join('');
}

function base64(text: string) {
  let bin = '';
  for (const b of new TextEncoder().encode(text)) bin += String.fromCharCode(b);
  return btoa(bin);
}

const ours = (path: string) => path === 'repertoire.json' || /^revisions\/\d{4}-\d{2}\.json$/.test(path);

async function remoteFiles(c: Config): Promise<Map<string, string>> {
  const res = await github(c, '/git/trees/HEAD?recursive=1');
  if (res.status === 409) return new Map(); // dépôt encore vide
  if (!res.ok) throw new Error(`Dépôt « ${c.repo} » introuvable avec cette clé.`);
  const { tree } = (await res.json()) as { tree: { path: string; sha: string }[] };
  return new Map(tree.filter((f) => ours(f.path)).map((f) => [f.path, f.sha]));
}

/**
 * Versions distantes déjà fusionnées dans l'état en mémoire. Volontairement pas
 * enregistré : si les données locales disparaissaient sans cette liste, on
 * écraserait le dépôt avec un état vide.
 */
const seen = new Map<string, string>();

/** Une passe complète. `done` est faux s'il faut recommencer. */
async function pass(c: Config): Promise<{ done: boolean; news: boolean }> {
  const remote = await remoteFiles(c);
  for (const { path, text } of allFiles()) {
    const sha = await gitSha(text);
    if (remote.get(path) === sha) seen.set(path, sha);
  }
  const missing = [...remote].filter(([path, sha]) => seen.get(path) !== sha);
  const pulled = await Promise.all(
    missing.map(async ([path, sha]) => {
      const res = await github(c, `/git/blobs/${sha}`, { headers: { accept: 'application/vnd.github.raw+json' } });
      if (!res.ok) throw new Error(`Lecture de ${path} impossible (${res.status}).`);
      return { path, text: await res.text() };
    }),
  );
  const news = pulled.length > 0 && mergeFiles(pulled);
  await persist();
  for (const [path, sha] of missing) seen.set(path, sha);

  for (const { path, text } of allFiles()) {
    const sha = remote.get(path);
    if ((await gitSha(text)) === sha) continue;
    const res = await github(c, `/contents/${path}`, {
      method: 'PUT',
      body: JSON.stringify({ message: 'Synchronisation Tabia', content: base64(text), sha }),
    });
    if (res.status === 409 || res.status === 422) return { done: false, news };
    if (!res.ok) throw new Error(`Envoi refusé par GitHub (${res.status}). Vérifie la permission « Contents : Read and write ».`);
    seen.set(path, ((await res.json()) as { content: { sha: string } }).content.sha);
  }
  return { done: true, news };
}

let running: Promise<void> | null = null;
let again = false;

export function sync(): Promise<void> {
  if (running) {
    again = true;
    return running;
  }
  running = run().finally(() => {
    running = null;
    if (again) {
      again = false;
      if (status.state === 'idle') soon();
    }
  });
  return running;
}

async function run() {
  const c = config();
  if (!c) return set({ state: 'off' });
  set({ state: 'busy' });
  let news = false;
  try {
    for (let i = 0; ; i++) {
      const r = await pass(c);
      news ||= r.news;
      if (r.done) break;
      if (i === 5) throw new Error('Trop d’envois simultanés, réessaie dans un instant.');
      await new Promise((ok) => setTimeout(ok, 500 * (i + 1)));
    }
    if (config()?.token === c.token) saveConfig({ ...c, last: Date.now() });
    set({ state: 'idle' }, news);
  } catch (e) {
    set(e instanceof Offline ? { state: 'offline' } : { state: 'error', message: (e as Error).message }, news);
  }
}

let timer = 0;
/** Après une modification : attend une pause pour regrouper les envois. */
export function soon(delay = 8000) {
  if (!config()) return;
  clearTimeout(timer);
  timer = window.setTimeout(sync, delay);
}

export async function connect(repo: string, token: string) {
  repo = repo.trim().replace(/^https:\/\/github\.com\//, '').replace(/(\.git)?\/*$/, '');
  if (!/^[\w.-]+\/[\w.-]+$/.test(repo)) throw new Error('Écris le dépôt sous la forme ton-compte/tabia-donnees.');
  const c = { repo, token: token.trim() };
  if (!/^[\x21-\x7e]+$/.test(c.token)) throw new Error('Colle la clé GitHub, sans espace.');
  let res: Response;
  try {
    res = await github(c, '');
  } catch (e) {
    throw e instanceof Offline ? new Error('GitHub est injoignable. Vérifie ta connexion.') : e;
  }
  if (!res.ok) throw new Error('Dépôt introuvable avec cette clé. Vérifie son nom, et que la clé lui donne accès.');
  if (!((await res.json()) as { private: boolean }).private) {
    throw new Error('Ce dépôt est public : tout le monde verrait ton répertoire. Choisis un dépôt privé.');
  }
  seen.clear();
  saveConfig(c);
  await sync();
}

export function disconnect() {
  localStorage.removeItem(CONFIG);
  seen.clear();
  set({ state: 'off' });
}
