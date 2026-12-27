import { api, type Gaps, type Side } from './api';
import { cachedStats, connected, fetchStats, LEVELS, login, LoginNeeded, logout, TooFast } from './lichess';
import type { View } from './main';
import { $, esc, moveNumber, plural, report, san, sideName } from './ui';

const LEVEL = 'tabia.gaps.level';
const ONE_IN = 'tabia.gaps.onein';
const PAGE = 50;

export function gaps(app: HTMLElement, side: Side): View {
  let alive = true;
  let run = 0; // change de valeur pour arrêter la recherche en cours
  let shown = PAGE;
  let level = localStorage.getItem(LEVEL) ?? '1600';
  if (!LEVELS.some((l) => l.id === level)) level = '1600';
  let oneIn = Number(localStorage.getItem(ONE_IN)) || 50;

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
    <ol class="gaps"></ol>
    <div class="foot"></div>`;
  const status = $('.status', app);
  const list = $('.gaps', app);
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

  const wait = (ms: number) => new Promise((ok) => setTimeout(ok, ms));

  async function search() {
    const mine = ++run;
    const current = () => alive && mine === run;
    shown = PAGE;
    try {
      const known = await cachedStats(level).catch(() => []);
      if (!current()) return;
      api.addPositionStats(known, true);
      // Une seule requête à la fois, comme Lichess le demande.
      for (;;) {
        const g = api.gaps(side, oneIn);
        show(g);
        if (!g.next) return say(g.gaps.length ? '' : 'done', g);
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
      : `<p class="muted">${plural(g.gaps.length, 'trou')}, ${seen}. Les plus fréquents d’abord.</p>`;
  }

  function askLogin() {
    status.innerHTML = `<p>Les fréquences viennent des parties Lichess. Il faut un compte, gratuit. Tabia ne demande aucune permission dessus.</p>
      <button class="primary">Se connecter à Lichess</button>`;
    $('button', status).onclick = () => login().catch(report);
  }

  function show(g: Gaps) {
    list.innerHTML = g.gaps.slice(0, shown).map((x) => {
      const ply = x.line.length - 1;
      const before = x.line.slice(0, -1).map((m, i) => `${moveNumber(i)} ${esc(san(m))}`).join(' ');
      const last = x.line.length ? `${ply % 2 ? '' : moveNumber(ply)} <strong>${esc(san(x.line[ply]))}</strong>` : '<strong>Ton premier coup</strong>';
      return `<li><a href="#/repertoire/${side}/${x.path.join(',')}">
        <span class="line">${before} ${last}</span>
        <span class="often">${often(x.chance)}</span></a></li>`;
    }).join('');
    const more = g.gaps.length - shown;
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
  return p > 0.4 ? `${Math.round(p * 100)} % des parties` : `1 partie sur ${Math.round(1 / p)}`;
}
