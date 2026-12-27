import { config, connect, disconnect, getStatus, sync } from './sync';
import { $, esc } from './ui';

const TOKEN_URL = 'https://github.com/settings/personal-access-tokens/new?name=Tabia&expires_in=366&contents=write';
const REPO_URL = 'https://github.com/new?name=tabia-donnees&visibility=private';

/** Bloc « Synchronisation » de l'accueil. */
export function syncBlock(): string {
  const c = config();
  const s = getStatus();
  if (!c) {
    return `<h2>Synchronisation</h2>
      <p class="muted">Ta progression est enregistrée sur cet appareil seulement.</p>
      <button data-sync="setup">Synchroniser mes appareils</button>`;
  }
  const when = c.last
    ? `Dernière synchro : ${new Date(c.last).toLocaleString('fr', { day: 'numeric', month: 'long', hour: '2-digit', minute: '2-digit' })}.`
    : 'Pas encore synchronisé.';
  const text =
    s.state === 'busy' ? 'Synchronisation en cours…'
    : s.state === 'offline' ? `Hors connexion. Tout est gardé ici et partira plus tard. ${when}`
    : s.state === 'error' ? s.message
    : when;
  return `<h2>Synchronisation</h2>
    <p class="${s.state === 'error' ? 'bad' : 'muted'}">${esc(text)}</p>
    <div class="row"><button data-sync="now" ${s.state === 'busy' ? 'disabled' : ''}>Synchroniser</button>
    <button class="quiet" data-sync="setup">Réglages</button></div>`;
}

export function bindSync(root: HTMLElement) {
  root.querySelectorAll<HTMLElement>('[data-sync]').forEach((b) => {
    b.onclick = () => (b.dataset.sync === 'now' ? void sync() : setup());
  });
}

function setup() {
  const c = config();
  const d = document.createElement('dialog');
  d.innerHTML = `<form method="dialog">
    <h2>Synchroniser mes appareils</h2>
    <p>Ta progression passe par un dépôt GitHub privé, à toi. Les étapes 1 et 2 sont à faire une seule fois.</p>
    <ol>
      <li><a href="${REPO_URL}" target="_blank" rel="noopener">Crée un dépôt privé</a> nommé <b>tabia-donnees</b>.</li>
      <li><a href="${TOKEN_URL}" target="_blank" rel="noopener">Crée une clé</a> avec ces réglages :
        <ul>
          <li>Repository access : <b>Only select repositories</b>, puis <b>tabia-donnees</b></li>
          <li>Permissions, Repository, <b>Contents : Read and write</b></li>
        </ul></li>
      <li>Colle la clé ici, sur chaque appareil. GitHub ne la montre qu’une fois : garde-la dans ton gestionnaire de mots de passe.</li>
    </ol>
    <label>Dépôt<input name="repo" value="${esc(c?.repo ?? '')}" placeholder="ton-compte/tabia-donnees" autocapitalize="none" autocomplete="username" spellcheck="false"></label>
    <label>Clé<input name="token" type="password" placeholder="github_pat_…" autocomplete="current-password"></label>
    <p class="result" role="status"></p>
    <div class="row"><button class="primary" value="go">${c ? 'Remplacer la clé' : 'Connecter'}</button>
      <button value="close">Fermer</button>
      ${c ? '<button class="quiet" value="off">Déconnecter cet appareil</button>' : ''}</div>
  </form>`;
  document.body.append(d);
  d.onclose = () => d.remove();
  const form = $<HTMLFormElement>('form', d);
  const field = (n: string) => (form.elements.namedItem(n) as HTMLInputElement).value;
  form.onsubmit = async (e) => {
    const b = (e as SubmitEvent).submitter as HTMLButtonElement;
    if (b.value === 'close') return;
    if (b.value === 'off') return disconnect();
    e.preventDefault();
    b.disabled = true;
    $('.result', d).textContent = 'Connexion à GitHub…';
    try {
      await connect(field('repo'), field('token'));
      const s = getStatus();
      if (s.state === 'error') throw new Error(s.message);
      if (s.state === 'offline') throw new Error('GitHub ne répond plus. La synchro reprendra toute seule.');
      d.close();
    } catch (err) {
      $('.result', d).textContent = (err as Error).message;
    } finally {
      b.disabled = false;
    }
  };
  d.showModal();
}
