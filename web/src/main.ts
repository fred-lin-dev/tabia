import 'chessground/assets/chessground.base.css';
import 'chessground/assets/chessground.brown.css';
import 'chessground/assets/chessground.cburnett.css';
import './style.css';
import { onChange, reload, start, type Side } from './api';
import { gaps } from './gaps';
import { home } from './home';
import { finishLogin } from './lichess';
import { repertoire } from './repertoire';
import { countMissed, training } from './training';
import { onStatus, soon, sync } from './sync';
import { $, toast } from './ui';

/** Une vue renvoie de quoi se nettoyer quand on la quitte. */
export type View = {
  key?: (e: KeyboardEvent) => void;
  update?: (parts: string[]) => boolean;
  /** Les données ont pu changer (autre appareil, autre onglet) ou la synchro avance. */
  refresh?: () => void;
  leave?: () => void;
};

const SIDE = 'tabia.side';

let view: View = {};

function route() {
  const parts = location.hash.replace(/^#\/?/, '').split('/');
  // Répertoire et Trous rouvrent la dernière couleur utilisée.
  if ((parts[0] === 'repertoire' || parts[0] === 'trous') && (parts[1] === 'white' || parts[1] === 'black')) localStorage.setItem(SIDE, parts[1]);
  const last = localStorage.getItem(SIDE) === 'black' ? 'black' : 'white';
  document.querySelectorAll<HTMLAnchorElement>('[data-nav=repertoire], [data-nav=trous]').forEach((a) => (a.href = `#/${a.dataset.nav}/${last}`));
  if (view.update?.(parts)) return;
  view.leave?.();
  const app = $('#app');
  const side = parts[1] === 'white' || parts[1] === 'black' ? (parts[1] as Side) : undefined;
  if (parts[0] === 'repertoire') view = repertoire(app, side ?? 'white', parts[2] ?? '');
  else if (parts[0] === 'revision') view = training(app, { side });
  else if (parts[0] === 'boucle') view = training(app, { side: side ?? 'white', loop: (parts[2] ?? '').split(',').filter(Boolean) });
  else if (parts[0] === 'trous') view = gaps(app, side ?? 'white');
  else view = home(app);
  document.querySelectorAll<HTMLElement>('[data-nav]').forEach((a) => {
    const on = a.dataset.nav === (parts[0] === 'repertoire' || parts[0] === 'trous' ? parts[0] : 'home');
    if (on) a.setAttribute('aria-current', 'page');
    else a.removeAttribute('aria-current');
  });
}

async function main() {
  try {
    await start();
  } catch (e) {
    const p = document.createElement('p');
    p.textContent = `Tabia n’a pas pu démarrer. ${e instanceof Error ? e.message : e}`;
    $('#app').className = 'home';
    $('#app').replaceChildren(p);
    return;
  }
  // Faute laissée par une fermeture en pleine révision.
  await countMissed().catch((e) => console.warn('Faute non comptée', e));
  navigator.storage?.persist?.().catch(() => {});
  addEventListener('hashchange', route);
  addEventListener('keydown', (e) => {
    const t = e.target as HTMLElement;
    if (e.ctrlKey || e.metaKey || e.altKey || t.closest('input, textarea, select, dialog')) return;
    view.key?.(e);
  });
  onChange(() => soon());
  let failed = '';
  onStatus((s, news) => {
    // L'accueil affiche déjà les erreurs ; ailleurs, on les signale une fois.
    if (s.state === 'error' && s.message !== failed) toast(`Synchro : ${s.message}`);
    if (s.state === 'error') failed = s.message;
    if (s.state === 'idle') failed = '';
    if (news || location.hash.replace(/^#\/?/, '') === '') view.refresh?.();
  });
  document.addEventListener('visibilitychange', async () => {
    if (!document.hidden && (await reload().catch(() => false))) view.refresh?.();
    sync();
  });
  addEventListener('online', () => sync());
  await finishLogin().catch((e) => toast((e as Error).message));
  route();
  sync();
}

/** Une nouvelle version est prête, mais on attend un moment calme pour l'afficher. */
let updateReady = false;

/** Recharge si rien n'est en cours : ni révision, ni fenêtre ouverte, ni saisie. */
function applyUpdate() {
  if (!updateReady || /^#\/(revision|boucle)/.test(location.hash)) return;
  if (document.querySelector('dialog[open]') || document.activeElement?.matches('input, textarea, select')) return;
  updateReady = false;
  location.reload(); // l'adresse contient la ligne affichée : elle est conservée
}

function watchUpdates() {
  const sw = navigator.serviceWorker;
  let installed = sw.controller !== null; // faux à la toute première visite
  sw.addEventListener('controllerchange', () => {
    updateReady = installed;
    installed = true;
    applyUpdate();
  });
  sw.register('sw.js', { updateViaCache: 'none' })
    .then((reg) => {
      // Une application installée peut rester ouverte des jours sans se recharger.
      document.addEventListener('visibilitychange', () => {
        if (!document.hidden) reg.update().catch(() => {});
      });
    })
    .catch((e) => console.warn('Copie hors ligne impossible', e));
  setInterval(applyUpdate, 3000);
}

if (import.meta.env.PROD && 'serviceWorker' in navigator) watchUpdates();
main();
