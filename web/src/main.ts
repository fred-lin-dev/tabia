import 'chessground/assets/chessground.base.css';
import 'chessground/assets/chessground.brown.css';
import 'chessground/assets/chessground.cburnett.css';
import './style.css';
import { flushReviews, pendingCount, type Side } from './api';
import { home } from './home';
import { repertoire } from './repertoire';
import { review } from './review';
import { $, report } from './ui';

/** Une vue renvoie de quoi se nettoyer quand on la quitte. */
export type View = { key?: (e: KeyboardEvent) => void; update?: (parts: string[]) => boolean; leave?: () => void };

let view: View = {};

function route() {
  const parts = location.hash.replace(/^#\/?/, '').split('/');
  if (view.update?.(parts)) return;
  view.leave?.();
  const app = $('#app');
  const side = parts[1] === 'white' || parts[1] === 'black' ? (parts[1] as Side) : undefined;
  if (parts[0] === 'repertoire') view = repertoire(app, side ?? 'white', parts[2] ?? '');
  else if (parts[0] === 'revision') view = review(app, side);
  else view = home(app);
  document.querySelectorAll<HTMLElement>('[data-nav]').forEach((a) => {
    const on = a.dataset.nav === (parts[0] === 'repertoire' ? 'repertoire' : 'home');
    if (on) a.setAttribute('aria-current', 'page');
    else a.removeAttribute('aria-current');
  });
}

addEventListener('hashchange', route);
addEventListener('keydown', (e) => {
  const t = e.target as HTMLElement;
  if (e.ctrlKey || e.metaKey || e.altKey || t.closest('input, textarea, select, dialog')) return;
  view.key?.(e);
});
setInterval(() => {
  if (pendingCount()) flushReviews().catch(() => {});
}, 10_000);

route();
flushReviews().catch(report);
