import { api, type Card, type Side } from './api';
import type { View } from './main';
import { soon } from './sync';
import { $, Board, esc, moveNumber, moveText, plural, report, squares, toDests } from './ui';

type Phase = 'ask' | 'right' | 'wrong';

const days = (n: number) => (n < 31 ? `${n} j` : n < 365 ? `${Math.round(n / 30)} mois` : `${(n / 365).toFixed(1).replace('.', ',').replace(',0', '')} an${n >= 730 ? 's' : ''}`);

/**
 * Faute en attente. Elle est gardée dès le mauvais coup, pour survivre à une
 * fermeture de l'application, mais reste annulable tant qu'elle n'est pas comptée.
 */
const PENDING = 'tabia.missed';
type Missed = Pick<Card, 'side' | 'key' | 'version'> & { played: string };

/** Compte la faute en attente, s'il y en a une. Le cœur refuse les doublons. */
export async function countMissed() {
  const m = JSON.parse(localStorage.getItem(PENDING) ?? 'null') as Missed | null;
  if (!m) return;
  await api.answer(m, 1, m.played);
  localStorage.removeItem(PENDING);
}

export function review(app: HTMLElement, side?: Side): View {
  let alive = true;
  let queue: Card[] = [];
  let card: Card;
  let phase: Phase = 'ask';
  let played = '';
  let slipAllowed = false;
  let done = 0;
  let right = 0;
  const failed = new Set<Card>(); // ratées dans cette séance, à rejouer sans note
  const missed: Card[] = [];

  app.className = 'play';
  app.innerHTML = `
    <div class="board-area"><div class="board"></div></div>
    <section class="panel" aria-live="polite"><p class="muted">Chargement…</p></section>`;
  const board = new Board($('.board', app));
  const panel = $('.panel', app);
  board.onMove = (uci) => answer(uci);

  (async () => {
    try {
      queue = (await api.queue(side)).cards;
      if (alive) next();
    } catch (e) {
      if (alive) panel.innerHTML = `<h2>Révision impossible</h2><p>${esc(String((e as Error).message))}</p><a class="button" href="#/">Retour</a>`;
    }
  })();

  function next() {
    const c = queue.shift();
    if (!c) return finish();
    card = c;
    ask(true);
  }

  function ask(animate: boolean) {
    phase = 'ask';
    played = '';
    const c = card;
    const show = () =>
      board.set({
        fen: c.key,
        orientation: c.side,
        turnColor: c.side,
        check: c.check,
        lastMove: c.last_move ? squares(c.last_move) : undefined,
        movable: { color: c.side, dests: toDests(c.dests) },
        drawable: { autoShapes: [] },
      });
    if (animate && c.previous_key) {
      // On montre la position d'avant, puis le coup adverse se joue.
      board.set({ animation: { enabled: false } });
      board.set({ fen: c.previous_key, orientation: c.side, lastMove: undefined, check: false, movable: { color: undefined }, drawable: { autoShapes: [] } });
      board.set({ animation: { enabled: true } });
      setTimeout(() => alive && card === c && phase === 'ask' && show(), 250);
    } else show();
    render();
  }

  function answer(uci: string) {
    const ok = card.answers.find((a) => a.uci === uci);
    if (phase === 'wrong') {
      if (!ok) return showSolution();
      // Le bon coup a été rejoué : on note l'erreur et la carte reviendra plus tard.
      if (!failed.has(card)) {
        failed.add(card);
        missed.push(card);
        done++;
        countMissed().catch(report);
      }
      queue.splice(Math.min(4, queue.length), 0, card);
      board.set({ fen: ok.key, drawable: { autoShapes: [] }, movable: { color: undefined } });
      const c = card;
      setTimeout(() => alive && card === c && next(), 500);
      return;
    }
    if (phase !== 'ask') return;
    played = uci;
    if (!ok) {
      slipAllowed = !failed.has(card);
      return reveal();
    }
    phase = 'right';
    board.set({ fen: ok.key, lastMove: squares(uci), check: false, movable: { color: undefined } });
    render();
  }

  function reveal() {
    phase = 'wrong';
    if (!failed.has(card)) {
      const { side, key, version } = card;
      localStorage.setItem(PENDING, JSON.stringify({ side, key, version, played } satisfies Missed));
    }
    showSolution();
    render();
  }

  function showSolution() {
    const green = card.answers.map((a) => ({ orig: squares(a.uci)[0], dest: squares(a.uci)[1], brush: 'green' }));
    const bad = played ? [{ orig: squares(played)[0], dest: squares(played)[1], brush: 'red' }] : [];
    board.set({
      fen: card.key,
      turnColor: card.side,
      check: card.check,
      lastMove: card.last_move ? squares(card.last_move) : undefined,
      movable: { color: card.side, dests: toDests(card.dests) },
      drawable: { autoShapes: [...bad, ...green] },
    });
  }

  function grade(rating: number) {
    if (phase !== 'right') return;
    if (!failed.has(card)) {
      done++;
      right++;
      submit(rating);
    }
    next();
  }

  function submit(rating: number) {
    api.answer(card, rating, played).catch(report);
  }

  function render() {
    const c = card;
    const again = failed.has(c);
    const line = c.line.map((m, i) => `${moveNumber(i)} ${moveText(m)}`).join(' ');
    const names = c.answers.map((a) => moveText(a.san)).join(' ou ');
    const others = c.answers.filter((a) => a.uci !== played).map((a) => moveText(a.san));
    const open = `<a href="#/repertoire/${c.side}/${c.path.join(',')}">Ouvrir dans le répertoire</a>`;
    const note = c.note ? `<p class="note">${esc(c.note)}</p>` : '';
    const tag = again ? 'À rejouer' : c.is_new ? 'Nouvelle' : 'Révision';
    let body = '';
    if (phase === 'ask') {
      body = `<h2>À toi de jouer</h2>
        <div class="row"><button data-do="reveal">Je ne sais pas</button></div>`;
    } else if (phase === 'wrong') {
      body = `<h2 class="bad">${played ? 'Raté' : 'Voici ton coup'}</h2>
        <p>Joue <strong>${names}</strong> pour continuer.</p>${note}
        ${played && slipAllowed ? '<div class="row"><button data-do="slip">Erreur de manipulation, je rejoue</button></div>' : ''}
        <p>${open}</p>`;
    } else {
      const btn = (r: number, label: string, cls = '') =>
        `<button class="${cls}" data-rate="${r}">${label}<small>${days(c.intervals[r - 1])}</small></button>`;
      body = `<h2 class="good">Juste</h2>
        <div class="row grades">${again
          ? '<button class="primary" data-rate="3">Continuer</button>'
          : btn(2, 'Difficile') + btn(3, 'Bien', 'primary') + btn(4, 'Facile')}</div>
        ${others.length ? `<p>Aussi dans ton répertoire : ${others.join(', ')}.</p>` : ''}${note}
        <p>${open}</p>`;
    }
    panel.innerHTML = `
      <p class="muted">${tag}, encore ${plural(queue.length + 1, 'position')}</p>
      ${body}
      <p class="line">${line || 'Position de départ'}</p>`;
    panel.querySelectorAll<HTMLElement>('[data-rate]').forEach((b) => (b.onclick = () => grade(Number(b.dataset.rate))));
    const act = panel.querySelector<HTMLElement>('[data-do]');
    if (act) act.onclick = () => {
      if (act.dataset.do !== 'slip') return reveal();
      localStorage.removeItem(PENDING);
      ask(false);
    };
  }

  function finish() {
    soon(0);
    app.className = 'home';
    app.innerHTML = done
      ? `<h1>Séance terminée</h1>
        <p>${plural(right, 'réponse juste', 'réponses justes')} sur ${done}.</p>
        ${missed.length ? `<h2>À retravailler</h2><ul class="missed">${missed.map((c) => `
          <li><a href="#/repertoire/${c.side}/${c.path.join(',')}">${c.line.map((m, i) => `${moveNumber(i)} ${moveText(m)}`).join(' ') || 'Position de départ'}</a>
          <strong>${c.answers.map((a) => moveText(a.san)).join(' ou ')}</strong></li>`).join('')}</ul>` : ''}
        <a class="button primary" href="#/">Retour à l’accueil</a>`
      : `<h1>Rien à réviser</h1><p>Aucune position n’est prévue aujourd’hui.</p><a class="button" href="#/">Retour à l’accueil</a>`;
  }

  return {
    leave: () => {
      alive = false;
      countMissed().catch(report);
    },
    key: (e) => {
      const onButton = (e.target as HTMLElement).closest('button, a');
      if (phase === 'right' && card) {
        if ((e.key === 'Enter' || e.key === ' ') && !onButton) {
          e.preventDefault();
          grade(3);
        } else if (['1', '2', '3'].includes(e.key)) grade(Number(e.key) + 1);
      }
    },
  };
}
