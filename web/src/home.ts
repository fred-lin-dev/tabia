import { api, flushReviews, type Stats } from './api';
import type { View } from './main';
import { $, plural, report, sideName } from './ui';

export function home(app: HTMLElement): View {
  let alive = true;
  app.className = 'home';
  app.innerHTML = '<p class="muted">Chargement…</p>';

  async function load() {
    try {
      await flushReviews();
      const s = await api.stats();
      if (alive) render(s);
    } catch (e) {
      if (!alive) return;
      app.innerHTML = `<h1>Connexion impossible</h1><p></p><button class="primary">Réessayer</button>`;
      $('p', app).textContent = e instanceof Error ? e.message : String(e);
      $('button', app).onclick = load;
    }
  }

  function render(s: Stats) {
    const total = s.sides.reduce((n, x) => n + x.due + x.new_today, 0);
    const positions = s.sides.reduce((n, x) => n + x.positions, 0);
    if (!positions) {
      app.innerHTML = `
        <h1>Ton répertoire est vide</h1>
        <p>Importe un PGN, par exemple une étude Lichess, ou joue tes premières lignes sur l’échiquier.</p>
        <div class="row">
          <a class="button primary" href="#/repertoire/white">Commencer avec les Blancs</a>
          <a class="button" href="#/repertoire/black">Commencer avec les Noirs</a>
        </div>`;
      return;
    }
    const next = s.next_due && new Date(s.next_due).toLocaleDateString('fr', { weekday: 'long', day: 'numeric', month: 'long' });
    app.innerHTML = `
      <h1>${total ? `${plural(total, 'position')} à réviser` : 'Tout est à jour'}</h1>
      ${total
        ? '<a class="button primary big" href="#/revision/all">Réviser</a>'
        : next ? `<p>Prochaine révision : ${next}.</p>` : ''}
      <table>
        <thead><tr><th></th><th>À revoir</th><th>Nouvelles</th><th>Apprises</th><th><span class="sr">Action</span></th></tr></thead>
        <tbody>${s.sides.map((x) => `
          <tr>
            <th scope="row"><a href="#/repertoire/${x.side}"><i class="disc ${x.side}"></i>${sideName(x.side)}</a></th>
            <td>${x.due}</td><td>${x.new_today}</td><td>${x.learned} / ${x.positions}</td>
            <td>${x.due + x.new_today ? `<a class="button" href="#/revision/${x.side}" aria-label="Réviser les ${sideName(x.side)}">Réviser</a>` : ''}</td>
          </tr>`).join('')}
        </tbody>
      </table>
      <p class="muted">${plural(s.reviewed_today, 'réponse')} aujourd’hui${
        s.retention === null ? '' : `, ${Math.round(s.retention * 100)} % justes sur 30 jours`}.</p>
      <label class="setting">Nouvelles positions par jour
        <input type="number" min="0" max="9999" inputmode="numeric" value="${s.new_per_day}"></label>`;
    $<HTMLInputElement>('.setting input', app).onchange = async (e) => {
      const n = (e.target as HTMLInputElement).valueAsNumber;
      if (!Number.isInteger(n) || n < 0) return load();
      await api.setNewPerDay(n).catch(report);
      load();
    };
  }

  load();
  return { leave: () => (alive = false) };
}
