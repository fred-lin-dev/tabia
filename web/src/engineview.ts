import { api, type Line } from './api';
import { analyse, LINES, stop, type Analysis, type Suggestion } from './engine';
import { $, esc, moveNumber, san } from './ui';

const ON = 'tabia.engine';

function score(s: Suggestion['score']) {
  if ('mate' in s) return `${s.mate < 0 ? '−' : ''}M${Math.abs(s.mate)}`;
  const v = (Math.abs(s.cp) / 100).toFixed(2).replace('.', ',');
  return s.cp === 0 ? v : `${s.cp > 0 ? '+' : '−'}${v}`;
}

/**
 * Bloc Stockfish. Sa hauteur ne dépend que du bouton, jamais des résultats :
 * ce qui est en dessous garde sa place d'un coup à l'autre.
 */
export function engineBlock(root: HTMLElement, play: (uci: string) => void, best: (uci: string | null) => void) {
  let on = localStorage.getItem(ON) === '1';
  let line: Line | null = null;
  let shown = ''; // position en cours d'analyse
  let timer = 0;
  let latest: Analysis | null = null;

  root.className = 'engine';
  root.innerHTML = `
    <div class="engine-head"><button aria-pressed="false">Stockfish</button><span class="muted"></span></div>
    <div class="engine-lines"></div>`;
  const toggle = $('button', root);
  const info = $('span', root);
  const rows = $('.engine-lines', root);
  toggle.onclick = () => {
    on = !on;
    localStorage.setItem(ON, on ? '1' : '0');
    refresh();
  };

  function refresh() {
    toggle.setAttribute('aria-pressed', String(on));
    rows.hidden = !on;
    if (!on || !line) {
      reset();
      info.textContent = on ? '' : 'Désactivé';
      return;
    }
    if (shown === line.key) return;
    reset();
    shown = line.key;
    if (!Object.keys(line.dests).length) {
      info.textContent = line.check ? 'Échec et mat' : 'Pat';
      return;
    }
    info.textContent = 'Analyse…';
    const l = line;
    analyse({
      key: l.key,
      turn: l.turn,
      update: (a) => {
        latest = a;
        // Le moteur envoie des dizaines de lignes par seconde : on regroupe.
        if (a.done) draw(l);
        else timer ||= window.setTimeout(() => draw(l), 200);
      },
      fail: (m) => {
        shown = '';
        info.textContent = m;
      },
    });
  }

  function reset() {
    stop();
    clearTimeout(timer);
    [timer, latest, shown] = [0, null, ''];
    rows.replaceChildren();
    best(null);
  }

  function draw(l: Line) {
    clearTimeout(timer);
    timer = 0;
    if (!latest || shown !== l.key) return;
    const ply = l.nodes.length;
    info.textContent = `Profondeur ${latest.depth}${latest.done ? '' : '…'}`;
    rows.innerHTML = latest.lines.slice(0, LINES).map((s) => {
      const [first, ...rest] = api.sans(l.key, s.moves);
      const tail = rest.map((m, i) => `${moveNumber(ply + i + 1)} ${esc(san(m))}`).join(' ');
      return `<button data-uci="${s.moves[0]}"><span class="score">${score(s.score)}</span><strong>${esc(san(first))}</strong><span class="tail">${tail}</span></button>`;
    }).join('');
    best(latest.lines[0]?.moves[0] ?? null);
  }

  // Un seul écouteur : les lignes sont redessinées sans cesse, un clic à cheval
  // sur deux dessins serait perdu avec onclick sur chaque bouton.
  let pressed = '';
  rows.onpointerdown = (e) => {
    pressed = (e.target as HTMLElement).closest<HTMLElement>('[data-uci]')?.dataset.uci ?? '';
  };
  rows.onkeydown = () => (pressed = '');
  rows.onclick = (e) => {
    const b = (e.target as HTMLElement).closest<HTMLElement>('[data-uci]');
    const uci = pressed || b?.dataset.uci;
    pressed = '';
    if (uci) play(uci);
  };

  refresh();
  return {
    show(l: Line) {
      line = l;
      refresh();
    },
    leave: reset,
  };
}
