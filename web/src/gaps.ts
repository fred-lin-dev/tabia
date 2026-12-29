import { api, type Gap, type Gaps, type Side } from './api';
import { cachedStats, connected, fetchStats, LEVELS, login, LoginNeeded, logout, TooFast } from './lichess';
import type { View } from './main';
import { $, esc, moveNumber, moveText, plural, report, sideName } from './ui';

const LEVEL = 'tabia.gaps.level';
const ONE_IN = 'tabia.gaps.onein';
const PAGE = 50;
/** Lignes à terminer montrées d'abord : les trous restent visibles dessous. */
const FEW = 5;

function settings() {
  const level = localStorage.getItem(LEVEL) ?? '';
  return {
    level: LEVELS.some((l) => l.id === level) ? level : '1600',
    oneIn: Number(localStorage.getItem(ONE_IN)) || 50,
  };
}

const wait = (ms: number) => new Promise((ok) => setTimeout(ok, ms));

/** Niveau dont les statistiques sont dans le cœur. */
let loaded = '';

async function loadStats(level: string, current: () => boolean) {
  const known = await cachedStats(level).catch(() => []);
  if (!current()) return false;
  api.addPositionStats(known, true);
  loaded = level;
  return true;
}

/** Après un refus de Lichess, on n'insiste pas avant cette heure. */
let quietUntil = 0;

/**
 * Dit si une ligne passe sous le seuil de la page Trous, et à quel coup.
 * Discret : sans statistiques, on ne dit rien.
 */
export async function rarity(side: Side, moves: string[], current: () => boolean) {
  const { level, oneIn } = settings();
  if (loaded !== level && !(await loadStats(level, current))) return null;
  for (;;) {
    const o = api.odds(side, moves, oneIn);
    if (o === 'unknown') return null;
    if ('known' in o) {
      const { chance, at_most, crossed } = o.known;
      return crossed === null ? null : { ply: crossed, oneIn, often: at_most && chance >= 0.001 ? `au plus ${often(chance)}` : often(chance) };
    }
    if (!connected() || Date.now() < quietUntil) return null;
    await wait(200); // ne demande rien pour une position seulement traversée
    if (!current()) return null;
    try {
      const s = await fetchStats(level, o.need);
      if (loaded !== level) return null;
      api.addPositionStats([s], false);
    } catch {
      quietUntil = Date.now() + 61_000;
      return null;
    }
    if (!current()) return null;
  }
}

/** Trous déjà proposés par « Trou suivant » : ils ne reviennent qu'une fois le tour fini. */
const passed = new Set<string>();

/**
 * Trou suivant depuis une ligne du répertoire, avec les réglages de la page
 * Trous. Renvoie null s'il n'y en a pas d'autre, ou si `current` devient faux.
 */
export async function nextGap(side: Side, moves: string[], say: (text: string) => void, current: () => boolean) {
  const { level, oneIn } = settings();
  if (!(await loadStats(level, current))) return null;
  let offline = false;
  let problem: Error | null = null;
  while (current()) {
    const g = api.nextGap(side, moves, oneIn, [...passed], offline);
    if (g === 'nothing') {
      if (problem) throw problem;
      if (!passed.size) return null;
      passed.clear();
    } else if ('found' in g) {
      passed.add(g.found.key);
      const { path, chance, unfinished } = g.found;
      return { path, often: [unfinished ? 'Ligne à terminer' : '', chance ? often(chance) : ''].filter(Boolean).join(', ') };
    } else {
      say('Recherche…');
      try {
        if (!connected()) throw new LoginNeeded('Connecte-toi d’abord à Lichess.');
        const s = await fetchStats(level, g.need);
        api.addPositionStats([s], false);
        await wait(150);
      } catch (e) {
        if (e instanceof TooFast) {
          say('Lichess demande une pause d’une minute…');
          await wait(61_000);
        } else {
          // Sans Lichess, on se contente de ce qui est déjà sur l'appareil.
          offline = true;
          problem = e as Error;
        }
      }
    }
  }
  return null;
}

export function gaps(app: HTMLElement, side: Side): View {
  let alive = true;
  let run = 0; // change de valeur pour arrêter la recherche en cours
  let shown = PAGE;
  let { level, oneIn } = settings();

  app.className = 'home';
  app.innerHTML = `
    <h1>Trous du répertoire</h1>
    <div class="row sides">
      ${(['white', 'black'] as const).map((s) => `<a class="button" href="#/trous/${s}" aria-current="${s === side}"><i class="disc ${s}"></i>${sideName(s)}</a>`).join('')}
    </div>
    <div class="filters">
      <label>Adversaires<select name="level">${LEVELS.map((l) => `<option value="${l.id}" ${l.id === level ? 'selected' : ''}>${l.name}</option>`).join('')}</select></label>
      <label>Réponses vues dans<select name="onein">${[20, 50, 100, 200].map((n) => `<option value="${n}" ${n === oneIn ? 'selected' : ''}>1 partie sur ${n}</option>`).join('')}</select></label>
    </div>
    <div class="status" role="status"></div>
    <section class="unfinished"></section>
    <ol class="gaps"></ol>
    <div class="foot"></div>`;
  const status = $('.status', app);
  const list = $('ol.gaps', app);
  const todo = $('.unfinished', app);
  let allTodo = false;
  const foot = $('.foot', app);

  $<HTMLSelectElement>('[name=level]', app).onchange = (e) => {
    level = (e.target as HTMLSelectElement).value;
    localStorage.setItem(LEVEL, level);
    search();
  };
  $<HTMLSelectElement>('[name=onein]', app).onchange = (e) => {
    oneIn = Number((e.target as HTMLSelectElement).value);
    localStorage.setItem(ONE_IN, String(oneIn));
    search();
  };

  async function search() {
    const mine = ++run;
    const current = () => alive && mine === run;
    shown = PAGE;
    try {
      if (!(await loadStats(level, current))) return;
      // Une seule requête à la fois, comme Lichess le demande.
      for (;;) {
        const g = api.gaps(side, oneIn);
        show(g);
        if (!g.next) return say(g.gaps.some((x) => !x.unfinished) ? '' : 'done', g);
        if (!connected()) return askLogin();
        say('busy', g);
        try {
          const s = await fetchStats(level, g.next);
          if (!current()) return;
          api.addPositionStats([s], false);
          await wait(150);
        } catch (e) {
          if (!current()) return;
          if (!(e instanceof TooFast)) throw e;
          status.innerHTML = '<p class="muted">Lichess demande une pause. La recherche reprend dans une minute.</p>';
          await wait(61_000);
        }
        if (!current()) return;
      }
    } catch (e) {
      if (!current()) return;
      if (e instanceof LoginNeeded) return askLogin();
      status.innerHTML = `<p class="bad">${esc((e as Error).message)}</p><button>Reprendre</button>`;
      $('button', status).onclick = search;
    }
  }

  function say(state: '' | 'busy' | 'done', g: Gaps) {
    const seen = plural(g.explored, 'position analysée', 'positions analysées');
    status.innerHTML =
      state === 'busy' ? `<p class="muted">Recherche en cours, ${seen}…</p>`
      : state === 'done' ? `<p>Aucun trou à ce niveau. Pour aller plus loin, choisis des réponses plus rares.</p>`
      : `<p class="muted">${plural(g.gaps.filter((x) => !x.unfinished).length, 'trou')}, ${seen}. Les plus fréquents d’abord.</p>`;
  }

  function askLogin() {
    status.innerHTML = `<p>Les fréquences viennent des parties Lichess. Il faut un compte, gratuit. Tabia ne demande aucune permission dessus.</p>
      <button class="primary">Se connecter à Lichess</button>`;
    $('button', status).onclick = () => login().catch(report);
  }

  function row(x: Gap) {
    const ply = x.line.length - 1;
    const before = x.line.slice(0, -1).map((m, i) => `${moveNumber(i)} ${moveText(m)}`).join(' ');
    const last = x.line.length ? `${ply % 2 ? '' : moveNumber(ply)} <strong>${moveText(x.line[ply])}</strong>` : '<strong>Ton premier coup</strong>';
    return `<li><a href="#/repertoire/${side}/${x.path.join(',')}">
      <span class="line">${before} ${last}</span>
      <span class="often">${x.chance ? often(x.chance) : ''}</span></a></li>`;
  }

  function show(g: Gaps) {
    const holes = g.gaps.filter((x) => !x.unfinished);
    const open = [...g.gaps.filter((x) => x.unfinished), ...g.unfinished];
    const few = allTodo ? open : open.slice(0, FEW);
    todo.innerHTML = open.length
      ? `<h2>${plural(open.length, 'ligne')} à terminer</h2>
        <p class="muted">Elles s’arrêtent sur un coup adverse, sans ta réponse.</p>
        <ul class="gaps">${few.map(row).join('')}</ul>
        ${open.length > few.length ? `<button>Voir les ${open.length} lignes</button>` : ''}
        ${holes.length ? '<h2>Réponses à prévoir</h2>' : ''}`
      : '';
    const all = todo.querySelector('button');
    if (all) all.onclick = () => {
      allTodo = true;
      show(g);
    };
    list.innerHTML = holes.slice(0, shown).map(row).join('');
    const more = holes.length - shown;
    foot.innerHTML = `${more > 0 ? `<button data-do="more">Voir ${plural(Math.min(more, PAGE), 'trou')} de plus</button>` : ''}
      ${connected() ? '<button class="quiet" data-do="logout">Déconnecter Lichess</button>' : ''}`;
    foot.querySelectorAll<HTMLElement>('button').forEach((b) => (b.onclick = () => {
      if (b.dataset.do === 'more') {
        shown += PAGE;
        return show(api.gaps(side, oneIn));
      }
      run++;
      logout();
      search();
    }));
  }

  search();
  return { leave: () => (alive = false) };
}

/** « 1 partie sur 8 », ou un pourcentage quand c'est plus parlant. */
function often(p: number) {
  if (p < 0.001) return 'moins de 1 partie sur 1000';
  return p > 0.4 ? `${Math.round(p * 100)} % des parties` : `1 partie sur ${Math.round(1 / p)}`;
}
