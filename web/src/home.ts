import { api, type Stats } from './api';
import type { View } from './main';
import { bindSync, syncBlock } from './syncview';
import { mode, setMode } from './training';
import { $, plural, report, sideName } from './ui';

export function home(app: HTMLElement): View {
  app.className = 'home';

  const load = () => api.stats().then(render, report);

  function render(s: Stats) {
    if (!app.classList.contains('home') || document.activeElement?.matches('.setting input')) return;
    const total = s.sides.reduce((n, x) => n + x.due + x.new_today, 0);
    const positions = s.sides.reduce((n, x) => n + x.positions, 0);
    if (!positions) {
      app.innerHTML = `
        <h1>Ton répertoire est vide</h1>
        <p>Importe un PGN, par exemple une étude Lichess, ou joue tes premières lignes sur l’échiquier.</p>
        <div class="row">
          <a class="button primary" href="#/repertoire/white">Commencer avec les Blancs</a>
          <a class="button" href="#/repertoire/black">Commencer avec les Noirs</a>
        </div>
        <section class="sync">${syncBlock()}</section>`;
      return bindSync(app);
    }
    const next = s.next_due && new Date(s.next_due).toLocaleDateString('fr', { weekday: 'long', day: 'numeric', month: 'long' });
    app.innerHTML = `
      <h1>${total ? `${plural(total, 'position')} à réviser` : 'Tout est à jour'}</h1>
      ${total
        ? '<a class="button primary big" href="#/revision/all">Réviser</a>'
        : next ? `<p>Prochaine révision : ${next}.</p>` : ''}
      <div class="row modes" role="group" aria-label="Façon de s’entraîner">
        <button data-mode="lines"><strong>Par lignes</strong><small>Coups enchaînés, comme en partie</small></button>
        <button data-mode="positions"><strong>Par positions</strong><small>Une position à la fois</small></button>
      </div>
      <table>
        <thead><tr><th></th><th>À revoir</th><th>Nouvelles</th><th>Apprises</th><th><span class="sr">Action</span></th></tr></thead>
        <tbody>${s.sides.map((x) => `
          <tr>
            <th scope="row"><a href="#/repertoire/${x.side}"><i class="disc ${x.side}"></i>${sideName(x.side)}</a></th>
            <td>${x.due}</td><td>${x.new_today}</td><td>${x.learned} / ${x.positions}</td>
            <td>${x.due + x.new_today ? `<a class="button" href="#/revision/${x.side}" aria-label="Réviser les ${sideName(x.side)}">Réviser</a>`
              : x.positions ? `<a class="button" href="#/boucle/${x.side}" aria-label="S’entraîner en boucle avec les ${sideName(x.side)}">Boucle</a>` : ''}</td>
          </tr>`).join('')}
        </tbody>
      </table>
      <p class="muted">${plural(s.reviewed_today, 'réponse')} aujourd’hui${
        s.retention === null ? '' : `, ${Math.round(s.retention * 100)} % justes sur 30 jours`}.</p>
      <label class="setting">Nouvelles positions par jour
        <input type="number" min="0" max="9999" inputmode="numeric" value="${s.new_per_day}"></label>
      <section class="sync">${syncBlock()}</section>`;
    bindSync(app);
    app.querySelectorAll<HTMLElement>('[data-mode]').forEach((b) => {
      b.setAttribute('aria-pressed', String(b.dataset.mode === mode()));
      b.onclick = () => {
        setMode(b.dataset.mode === 'positions' ? 'positions' : 'lines');
        load();
      };
    });
    const input = $<HTMLInputElement>('.setting input', app);
    input.onchange = async () => {
      const n = input.valueAsNumber;
      if (Number.isInteger(n) && n >= 0) await api.setNewPerDay(n).catch(report);
      input.blur();
      load();
    };
  }

  load();
  return { refresh: load };
}
