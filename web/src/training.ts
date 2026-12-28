// Séance d'entraînement : révision planifiée, ou boucle libre sur une ouverture.
import { api, type Answered, type Mode, type Side, type TrainCard, type TrainLine } from './api';
import type { View } from './main';
import { soon } from './sync';
import { $, Board, esc, mark, moveNumber, moveText, plural, report, squares, toDests } from './ui';

const MODE = 'tabia.mode';
export const mode = (): Mode => (localStorage.getItem(MODE) === 'positions' ? 'positions' : 'lines');
export const setMode = (m: Mode) => localStorage.setItem(MODE, m);

/** Réussites demandées pour une position nouvelle ou ratée. */
const ENOUGH = 2;
/** Temps pour voir ✓ ou ✗ sur l'échiquier avant la suite. */
const SHOW_MS = 650;
/** Combien de lignes passent avant qu'une ligne à refaire revienne. */
const COMEBACK = 2;

/**
 * Faute en attente. Elle est gardée dès le mauvais coup, pour survivre à une
 * fermeture de l'application, mais reste annulable tant qu'elle n'est pas comptée.
 */
const PENDING = 'tabia.missed';

/** Compte la faute en attente, s'il y en a une. Le cœur refuse les doublons. */
export async function countMissed() {
  const m = JSON.parse(localStorage.getItem(PENDING) ?? 'null') as Answered | null;
  if (!m) return;
  await api.answer(m, 1);
  localStorage.removeItem(PENDING);
}

/** Tours d'entraînement libre en cours, sur cet appareil. Le plus récent est en dernier. */
const LOOPS = 'tabia.loops';
const MAX_LOOPS = 20;
interface SavedLoop { id: string; round: number; wins: [string, number][]; failed: string[] }

function savedLoops(): SavedLoop[] {
  try {
    const list = JSON.parse(localStorage.getItem(LOOPS) ?? '[]');
    return Array.isArray(list) ? list : [];
  } catch {
    return [];
  }
}

type Phase = 'wait' | 'ask' | 'wrong';

/** Sans `loop`, révision du jour. Avec, boucle sur ce qui suit ces coups. */
export function training(app: HTMLElement, { side, loop }: { side?: Side; loop?: string[] }): View {
  let alive = true;
  let cards: Record<string, TrainCard> = {};
  let all: TrainLine[] = [];
  let queue: TrainLine[] = [];
  let line: TrainLine;
  let ply = 0;
  let phase: Phase = 'wait';
  let played = '';
  let feedback = '';
  let feedbackFor = ''; // position dont la réponse vient d'être jouée
  let mistakes = 0;
  let round = 1;
  let resumed = false; // tour repris, tant que rien n'a été joué
  let right = 0; // réussies au premier essai
  let tried = 0;

  const wins = new Map<string, number>();
  const seen = new Set<string>(); // déjà demandées
  const failed = new Set<string>();
  const counted = new Set<string>(); // faute déjà notée : une seule par séance
  const missed = new Map<string, { line: TrainLine; ply: number }>();

  app.className = 'play';
  app.innerHTML = `
    <div class="board-area"><div class="board"></div></div>
    <section class="panel" aria-live="polite"><p class="muted">Chargement…</p></section>`;
  const board = new Board($('.board', app));
  const panel = $('.panel', app);
  board.onMove = (uci) => answer(uci);

  (async () => {
    try {
      const t = loop ? await api.drill(side!, loop, mode()) : await api.review(side, mode());
      if (!alive) return;
      cards = t.cards;
      all = t.lines;
      if (loop) resume();
      queue = loop ? loopQueue() : [...all];
      next();
    } catch (e) {
      if (alive) panel.innerHTML = `<h2>Entraînement impossible</h2><p>${esc(String((e as Error).message))}</p><a class="button" href="#/">Retour</a>`;
    }
  })();

  const loopId = `${side}/${(loop ?? []).join(',')}`;

  function resume() {
    const saved = savedLoops().find((l) => l.id === loopId);
    if (!saved) return;
    round = saved.round;
    // Le répertoire a pu changer depuis.
    // Une position redevenue à revoir est redemandée, même si elle était faite.
    for (const [key, n] of saved.wins) if (cards[key] && cards[key].kind !== 'due') wins.set(key, n);
    for (const key of saved.failed) if (cards[key]) failed.add(key);
    resumed = wins.size > 0;
  }

  function saveLoop() {
    if (!loop) return;
    const others = savedLoops().filter((l) => l.id !== loopId);
    // Une nouvelle position ne l'est plus au retour : on retient qu'elle est encore à répéter.
    const again = [...wins.keys()].filter((k) => cards[k].kind === 'new');
    const now: SavedLoop = { id: loopId, round, wins: [...wins], failed: [...new Set([...failed, ...again])] };
    localStorage.setItem(LOOPS, JSON.stringify([...others, now].slice(-MAX_LOOPS)));
  }

  /** Oublie le tour en cours et repart du premier. */
  function restart() {
    round = 1;
    wins.clear();
    failed.clear();
    resumed = false;
    saveLoop();
    queue = loopQueue();
    next();
  }

  /** À revoir, puis nouvelles dans l'ordre du répertoire, puis le reste mélangé. */
  function loopQueue() {
    const rank = (l: TrainLine) => {
      const kinds = mine(l).map((k) => cards[k].kind);
      return kinds.includes('due') ? 0 : kinds.includes('new') ? 1 : 2;
    };
    return [0, 1, 2].flatMap((r) => {
      const group = all.filter((l) => rank(l) === r);
      return r === 1 ? group : shuffle(group);
    });
  }

  function shuffle<T>(list: T[]) {
    const out = [...list];
    for (let i = out.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      [out[i], out[j]] = [out[j], out[i]];
    }
    return out;
  }

  /** Continue plus tard, sauf si la vue a été quittée. */
  const later = (ms: number, f: () => void) => setTimeout(() => alive && f(), ms);

  const won = (key: string) => wins.get(key) ?? 0;

  function goal(key: string) {
    if (failed.has(key)) return ENOUGH;
    if (loop) return cards[key].kind === 'new' ? ENOUGH : 1;
    return { new: ENOUGH, due: 1, known: 0, locked: 0 }[cards[key].kind];
  }

  /** Mes positions d'une ligne, à partir d'un demi-coup. */
  const mine = (l: TrainLine, from = l.from) =>
    l.steps.slice(from).map((s) => s.key).filter((k) => cards[k] && turn(k) === l.side);
  const turn = (key: string): Side => (key.split(' ')[1] === 'w' ? 'white' : 'black');

  const unfinished = (l: TrainLine, from?: number) => mine(l, from).some((k) => won(k) < goal(k));
  const left = () => new Set([line, ...queue].flatMap((l) => mine(l)).filter((k) => won(k) < goal(k))).size;

  /** À jouer par moi, plutôt que tout seul. */
  const asked = (l: TrainLine, i: number) => {
    const key = l.steps[i].key;
    return i >= l.from && turn(key) === l.side && cards[key].kind !== 'locked' && won(key) < ENOUGH;
  };

  function next() {
    const l = queue.shift();
    if (!l) {
      if (!loop || !all.length) return finish();
      // Nouveau tour : on oublie les réussites, pas les réglages.
      round++;
      for (const key of seen) cards[key].kind = 'known';
      wins.clear();
      failed.clear();
      resumed = false;
      saveLoop();
      queue = loopQueue();
      return next();
    }
    if (!unfinished(l)) return next();
    line = l;
    feedback = '';
    // Le début déjà su passe d'un coup : on arrive juste avant le premier coup demandé.
    ply = l.steps.findIndex((_, i) => asked(l, i));
    if (ply < 1) return ask();
    const before = l.steps[ply - 1];
    board.set({ animation: { enabled: false } });
    place(before.key, ply > 1 ? l.steps[ply - 2].uci : undefined);
    board.set({ animation: { enabled: true } });
    later(300, ask);
  }

  function place(key: string, last?: string, check = false) {
    board.set({
      fen: key,
      orientation: line.side,
      turnColor: turn(key),
      check,
      lastMove: last ? squares(last) : undefined,
      movable: { color: undefined },
      drawable: { autoShapes: [] },
    });
  }

  function ask() {
    const key = line.steps[ply].key;
    phase = 'ask';
    played = '';
    place(key, line.steps[ply - 1]?.uci, cards[key].check);
    board.set({ movable: { color: line.side, dests: toDests(cards[key].dests) } });
    render();
  }

  /** Avance d'un demi-coup, puis attend ma réponse ou joue le suivant. */
  function forward() {
    phase = 'wait';
    const s = line.steps[ply++];
    place(s.to_key, s.uci);
    const own = turn(s.key) === line.side && feedbackFor === s.key;
    feedbackFor = '';
    if (own) board.set({ drawable: { autoShapes: [mark(s.uci, true)] } });
    if (ply >= line.steps.length || !unfinished(line, ply)) {
      if (unfinished(line)) queue.splice(Math.min(COMEBACK, queue.length), 0, line);
      return later(own ? SHOW_MS + 200 : SHOW_MS, next);
    }
    later(own ? SHOW_MS : 250, asked(line, ply) ? ask : forward);
  }

  function answer(uci: string) {
    const { key, uci: planned, san } = line.steps[ply];
    const card = cards[key];
    const ok = card.answers.find((a) => a.uci === uci);
    if (phase === 'wrong') {
      if (!ok) return showMistake(uci);
      commit(key);
      feedback = '';
    } else if (phase === 'ask') {
      played = uci;
      if (!ok) return reveal();
      if (!seen.has(key)) {
        tried++;
        right++;
        // La première réponse fixe la prochaine date. Un coup déjà su n'est pas renoté.
        if (card.kind === 'new' || card.kind === 'due') {
          api.answer({ side: line.side, key, version: card.version, played }, 3).then((v) => v !== null && (card.version = v), report);
        }
      }
      seen.add(key);
      wins.set(key, won(key) + 1);
      resumed = false;
      saveLoop();
      feedback = `<p class="good">${moveText(ok.san)}, juste.${uci === planned ? '' : ` Ici, la ligne continue avec ${moveText(san)}.`}</p>
        ${card.note ? `<p class="note">${esc(card.note)}</p>` : ''}`;
    } else return;
    phase = 'wait';
    render();
    if (uci === planned) {
      feedbackFor = key;
      return forward();
    }
    // Un autre coup de mon répertoire : on le montre, puis on reprend la ligne.
    place(ok.key, uci);
    board.set({ drawable: { autoShapes: [mark(uci, true)] } });
    later(1200, forward);
  }

  function reveal() {
    const { key } = line.steps[ply];
    phase = 'wrong';
    if (!counted.has(key)) {
      const miss: Answered = { side: line.side, key, version: cards[key].version, played };
      localStorage.setItem(PENDING, JSON.stringify(miss));
    }
    if (played) showMistake(played);
    else showSolution();
    render();
  }

  /** Laisse voir le mauvais coup avec une croix, puis montre la solution. */
  function showMistake(uci: string) {
    const { key } = line.steps[ply];
    const attempt = ++mistakes;
    board.set({ movable: { color: undefined }, drawable: { autoShapes: [mark(uci, false)] } });
    // « Erreur de manipulation » a pu relancer la question entre-temps.
    later(SHOW_MS, () => phase === 'wrong' && attempt === mistakes && line.steps[ply]?.key === key && showSolution());
  }

  /** La faute n'est plus annulable : la position est à refaire dans la séance. */
  function commit(key: string) {
    if (!seen.has(key)) tried++;
    seen.add(key);
    if (!missed.has(key)) missed.set(key, { line, ply });
    failed.add(key);
    counted.add(key);
    wins.set(key, 0);
    resumed = false;
    saveLoop();
    countMissed().catch(report);
  }

  function showSolution() {
    const { key } = line.steps[ply];
    const arrow = (uci: string, brush: string) => ({ orig: squares(uci)[0], dest: squares(uci)[1], brush });
    place(key, line.steps[ply - 1]?.uci, cards[key].check);
    board.set({
      movable: { color: line.side, dests: toDests(cards[key].dests) },
      drawable: { autoShapes: [...(played ? [arrow(played, 'red')] : []), ...cards[key].answers.map((a) => arrow(a.uci, 'green'))] },
    });
  }

  const text = (l: TrainLine, end: number) =>
    l.steps.slice(0, end).map((s, i) => `${moveNumber(i)} ${moveText(s.san)}`).join(' ') || 'Position de départ';
  const link = (l: TrainLine, end: number) => `#/repertoire/${l.side}/${l.steps.slice(0, end).map((s) => s.uci).join(',')}`;

  function render() {
    const { key } = line.steps[ply];
    const card = cards[key];
    const tag = failed.has(key) ? 'À refaire' : { new: 'Nouvelle', due: 'À revoir', known: loop ? `Tour ${round}` : 'Déjà sue', locked: '' }[card.kind];
    const body = phase === 'wrong'
      ? `<h2 class="bad">${played ? 'Raté' : 'Voici ton coup'}</h2>
        <p>Joue <strong>${card.answers.map((a) => moveText(a.san)).join(' ou ')}</strong> pour continuer.</p>
        ${card.note ? `<p class="note">${esc(card.note)}</p>` : ''}
        ${played ? '<div class="row"><button data-do="slip">Erreur de manipulation, je rejoue</button></div>' : ''}
        <p><a href="${link(line, ply)}">Ouvrir dans le répertoire</a></p>`
      : `${phase === 'ask' ? '<h2>À toi de jouer</h2>' : `<h2 class="good">${feedback ? 'Juste' : 'On continue'}</h2>`}
        <div class="row"><button data-do="reveal" ${phase === 'ask' ? '' : 'disabled'}>Je ne sais pas</button></div>
        <div class="feedback">${resumed
          ? '<p>Tu reprends là où tu t’étais arrêté.</p><button data-do="restart">Recommencer à zéro</button>' : feedback}</div>`;
    panel.innerHTML = `
      <div class="session"><p class="muted">${loop ? '<strong>Entraînement libre</strong><br>' : ''}${tag}, encore ${plural(left(), 'position')}</p>
        ${loop ? '<a class="button" href="#/">Arrêter</a>' : ''}</div>
      ${body}
      <p class="line">${text(line, ply)}</p>`;
    for (const act of panel.querySelectorAll<HTMLElement>('[data-do]')) act.onclick = () => {
      if (act.dataset.do === 'restart') restart();
      else if (act.dataset.do === 'slip') {
        localStorage.removeItem(PENDING);
        ask();
      } else if (phase === 'ask') reveal();
    };
  }

  function finish() {
    soon(0);
    app.className = 'home';
    const again = `<a class="button" href="#/boucle/${side ?? line?.side ?? 'white'}">Entraînement libre</a>`;
    const back = '<a class="button primary" href="#/">Retour à l’accueil</a>';
    app.innerHTML = loop
      ? `<h1>Rien à répéter ici</h1><p>Aucun de tes coups n’est enregistré après cette position.</p>${back}`
      : !tried
        ? `<h1>Rien à réviser</h1><p>Aucune position n’est prévue aujourd’hui.</p><div class="row">${back}${again}</div>`
        : `<h1>Séance terminée</h1>
          <p>${plural(right, 'position juste', 'positions justes')} du premier coup sur ${tried}.</p>
          ${missed.size ? `<h2>À retravailler</h2><ul class="missed">${[...missed].map(([key, m]) => `
            <li><a href="${link(m.line, m.ply)}">${text(m.line, m.ply)}</a>
            <strong>${cards[key].answers.map((a) => moveText(a.san)).join(' ou ')}</strong></li>`).join('')}</ul>` : ''}
          <div class="row">${back}${again}</div>`;
  }

  return {
    leave: () => {
      alive = false;
      countMissed().catch(report);
      if (loop) soon(0);
    },
  };
}
