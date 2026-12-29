import { api, type Line, type Side } from './api';
import { engineBlock } from './engineview';
import { nextGap, rarity } from './gaps';
import { login, LoginNeeded } from './lichess';
import type { View } from './main';
import { $, Board, esc, moveNumber, moveText, plural, report, sideName, squares, toast, toDests } from './ui';

export function repertoire(app: HTMLElement, side: Side, initial: string): View {
  let alive = true;
  let moves = split(initial);
  let ahead: string[] = moves; // ligne la plus longue parcourue, pour « suivant »
  let line: Line | null = null;
  let request = 0;

  app.className = 'play';
  app.innerHTML = `
    <div class="board-area">
      <div class="board"></div>
      <div class="row nav">
        <button data-go="start" aria-label="Début de la ligne">⏮</button>
        <button data-go="back" aria-label="Coup précédent">◀</button>
        <button data-go="next" aria-label="Coup suivant">▶</button>
        <button data-do="side"></button>
      </div>
    </div>
    <section class="panel">
      <div class="tools"><button data-do="gap"></button><button data-do="engine">Stockfish</button></div>
      <div class="infos muted"><span class="gap-info" role="status"></span><span class="engine-info"></span></div>
      <div class="engine"></div>
      <div class="content"></div>
      <div class="row files"><button data-do="loop">S’entraîner d’ici</button><button data-do="import">Importer un PGN</button><button data-do="export">Exporter</button></div>
    </section>
    <dialog></dialog>`;
  const board = new Board($('.board', app));
  const content = $('.content', app);
  board.onMove = (uci) => go([...moves, uci]);
  let best: string | null = null;
  const engine = engineBlock($('.engine', app), $('[data-do=engine]', app), $('.engine-info', app), (uci) => go([...moves, uci]), (uci) => {
    best = uci;
    if (line) drawArrows(line);
  });
  app.querySelectorAll<HTMLElement>('[data-go]').forEach((b) => (b.onclick = () => step(b.dataset.go!)));
  // Changer de couleur garde la position ouverte.
  const sideButton = $('[data-do=side]', app);
  sideButton.onclick = () => (location.hash = `#/repertoire/${side === 'white' ? 'black' : 'white'}/${moves.join(',')}`);
  $('[data-do=loop]', app).onclick = () => (location.hash = `#/boucle/${side}/${moves.join(',')}`);
  $('[data-do=import]', app).onclick = openImport;
  $('[data-do=export]', app).onclick = async () => {
    try {
      const a = document.createElement('a');
      a.href = URL.createObjectURL(new Blob([await api.export(side)], { type: 'application/x-chess-pgn' }));
      a.download = `tabia-${sideName(side).toLowerCase()}.pgn`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
    } catch (e) {
      report(e);
    }
  };

  // Trou suivant. Le texte à côté reste affiché tant qu'on est sur ce trou.
  const gapButton = $('[data-do=gap]', app);
  const gapInfo = $('.gap-info', app);
  let gapRun = 0;
  let gapAt = '';
  const place = () => `${side}/${moves.join(',')}`;

  function sayGap(text: string) {
    gapInfo.textContent = text;
  }

  /** Tu viens de jouer une réponse qui n'est pas encore enregistrée. */
  const hasDraft = (l: Line) => l.nodes.some((n, i) => !n.saved && (i % 2 === 0) === (side === 'white'));

  gapButton.onclick = async () => {
    const mine = ++gapRun;
    const from = place();
    const current = () => alive && mine === gapRun && place() === from;
    gapAt = from;
    sayGap('');
    try {
      if (line && hasDraft(line)) {
        if (!(await saveLine()) || !current()) return;
      }
      const g = await nextGap(side, moves, (t) => current() && sayGap(t), current);
      if (!current()) return;
      if (!g) return sayGap('Aucun autre trou.');
      go(g.path);
      gapAt = `${side}/${g.path.join(',')}`;
      sayGap(g.often);
    } catch (e) {
      if (!current()) return;
      if (!(e instanceof LoginNeeded)) return sayGap((e as Error).message);
      gapInfo.innerHTML = '<button class="quiet">Se connecter à Lichess</button>';
      $('button', gapInfo).onclick = () => login().catch(report);
    }
  };

  function split(s: string) {
    return s.split(',').filter(Boolean);
  }

  function go(m: string[]) {
    const hash = `#/repertoire/${side}/${m.join(',')}`;
    if (location.hash === hash) load();
    else location.hash = hash;
  }

  function step(where: string) {
    if (where === 'start' && moves.length) go([]);
    if (where === 'back' && moves.length) go(moves.slice(0, -1));
    if (where === 'next' && line) {
      const choices = line.moves;
      if (picking()) return go([...moves, choices[pick].uci]);
      // Coup déjà parcouru : on y revient, ou on le présélectionne s'il y a un choix.
      const again = ahead[moves.length];
      const i = choices.findIndex((m) => m.uci === again);
      if (choices.length > 1 && (i >= 0 || !again)) {
        pickAt = place();
        choose(Math.max(i, 0));
      } else if (again) go([...moves, again]);
      else if (choices.length) go([...moves, choices[0].uci]);
    }
  }

  // Choix du prochain coup au clavier, quand plusieurs sont enregistrés.
  let pick = 0;
  let pickAt = '';
  const picking = () => pickAt === place() && line !== null && pick < line.moves.length;

  /** `follow` : garder le coup visible dans la liste. Jamais à l'ouverture, qui ferait sortir l'échiquier de l'écran. */
  function choose(i: number, follow = false) {
    pick = i;
    showPick();
    if (follow) content.querySelector('.choices [aria-current]')?.scrollIntoView({ block: 'nearest' });
  }

  function stopPicking() {
    pickAt = '';
    showPick();
  }

  function showPick() {
    content.querySelectorAll('.choice').forEach((b, i) => {
      if (picking() && i === pick) b.setAttribute('aria-current', 'true');
      else b.removeAttribute('aria-current');
    });
    if (line) drawArrows(line);
  }

  async function load() {
    const mine = ++request;
    try {
      const l = await api.line(side, moves);
      if (!alive || mine !== request) return;
      line = l;
      render(l);
    } catch (e) {
      if (!alive || mine !== request) return;
      report(e);
      if (line) moves = line.nodes.map((n) => n.uci), render(line);
      else content.innerHTML = `<p>${esc((e as Error).message)}</p>`;
    }
  }

  function render(l: Line) {
    const mine = l.turn === side;
    const last = l.nodes.at(-1);
    if (gapAt !== place()) sayGap('');
    gapButton.textContent = hasDraft(l) ? 'Enregistrer et trou suivant' : 'Trou suivant';
    board.set({
      fen: l.key,
      orientation: side,
      turnColor: l.turn,
      check: l.check,
      lastMove: last ? squares(last.uci) : undefined,
      movable: { color: l.turn, dests: toDests(l.dests) },
    });
    engine.show(l);
    if (!picking()) pickAt = '';
    const swap = `Répertoire des ${sideName(side)}, passer aux ${sideName(side === 'white' ? 'black' : 'white')}`;
    sideButton.innerHTML = `<i class="disc ${side}"></i>${sideName(side)}`;
    sideButton.title = swap;
    sideButton.setAttribute('aria-label', swap);

    const unsaved = l.nodes.filter((n) => !n.saved).length;
    const list = l.nodes
      .map((n, i) => `${moveNumber(i)} <button class="mv ${n.saved ? '' : 'draft'}" data-ply="${i + 1}">${moveText(n.san)}</button>`)
      .join(' ');
    const choices = l.moves
      .map((m) => `<li>
          <button class="choice" data-uci="${m.uci}"><strong>${moveText(m.san)}</strong>
            <span class="muted">${m.cards ? plural(m.cards, 'position') + ' ensuite' : 'fin de ligne'}</span></button>
          <button class="quiet" data-del="${m.uci}" aria-label="Supprimer ${esc(m.san)}">Supprimer</button>
        </li>`)
      .join('');
    const title = mine ? 'Ton coup' : 'Réponses adverses prévues';
    const empty = mine ? 'Joue ton coup sur l’échiquier.' : 'Joue une réponse adverse à préparer.';
    // L'étiquette tient sur la ligne du titre : les boutons ne bougent pas.
    const known = l.transposes;
    const badge = known ? '<span class="badge">Transposition</span>' : '';
    const joined = known
      ? `<p class="joined">Tu as déjà cette position par <a href="#/repertoire/${side}/${known.map((m) => m[0]).join(',')}">${known.map((m, i) => `${i % 2 ? '' : `${moveNumber(i)} `}${moveText(m[1])}`).join(' ')}</a>. Enregistre pour relier les deux ordres de coups.</p>`
      : '';
    // Les choix d'abord : ils gardent la même place quand la ligne s'allonge.
    content.innerHTML = `
      <h2>${title}${badge}</h2>
      ${choices ? `<ul class="choices">${choices}</ul>` : `<p class="muted">${empty}</p>`}
      ${mine && l.moves.length > 1 ? '<p class="muted">Plusieurs coups enregistrés : chacun sera accepté en révision.</p>' : ''}
      ${l.due ? `<p class="muted">Prochaine révision : ${new Date(l.due).toLocaleDateString('fr', { day: 'numeric', month: 'long', year: 'numeric' })}.</p>` : ''}
      <p class="line">${list || 'Position de départ'}</p>
      ${joined}
      ${unsaved ? `<button class="primary save">Enregistrer la ligne (${plural(unsaved, 'nouveau coup', 'nouveaux coups')})</button>` : ''}
      ${unsaved ? '' : `<label class="note-edit">Note sur cette position<textarea rows="3">${esc(l.note)}</textarea></label>`}`;

    content.querySelectorAll<HTMLElement>('[data-ply]').forEach((b) => (b.onclick = () => go(moves.slice(0, Number(b.dataset.ply)))));
    content.querySelectorAll<HTMLElement>('[data-uci]').forEach((b) => (b.onclick = () => go([...moves, b.dataset.uci!])));
    hovered = '';
    content.querySelectorAll<HTMLElement>('.choices li').forEach((li, i) => {
      li.onpointerenter = (e) => e.pointerType === 'mouse' && hover(l.moves[i].uci);
      li.onpointerleave = () => hovered && hover('');
    });
    content.querySelectorAll<HTMLElement>('[data-del]').forEach((b) => (b.onclick = () => remove(l, b.dataset.del!)));
    showPick();
    showRarity(l);
    const save = content.querySelector<HTMLElement>('.save');
    if (save) save.onclick = saveLine;
    const note = content.querySelector('textarea');
    if (note) {
      const forSide = side;
      note.onchange = () => api.setNote(forSide, l.key, note.value).then(() => toast('Note enregistrée.'), report);
    }
  }

  /** Prévient quand la ligne devient trop rare pour valoir la peine d'être préparée. */
  async function showRarity(l: Line) {
    const current = () => alive && line === l;
    const r = await rarity(side, l.nodes.map((n) => n.uci), current).catch(() => null);
    if (!r || !current()) return;
    if (!l.transposes) $('h2', content).insertAdjacentHTML('beforeend', '<span class="badge rare">Rare</span>');
    const p = document.createElement('p');
    p.className = 'rarity';
    p.innerHTML = `Seuil de 1 partie sur ${r.oneIn} passé avec <strong>${Math.floor(r.ply / 2) + 1}${r.ply % 2 ? '...' : '.'} ${moveText(l.nodes[r.ply].san)}</strong>. Cette position arrive dans ${r.often} : tu peux t’arrêter ici.`;
    // Sous le bouton d'enregistrement, pour ne pas le déplacer.
    content.insertBefore(p, content.querySelector('.note-edit'));
  }

  let hovered = ''; // coup de la liste sous la souris
  function hover(uci: string) {
    hovered = uci;
    if (line) drawArrows(line);
  }

  /** Tes coups enregistrés, plus le meilleur de Stockfish en jaune. */
  function drawArrows(l: Line) {
    const arrow = (uci: string, brush: string) => ({ orig: squares(uci)[0], dest: squares(uci)[1], brush });
    // Pendant un choix au clavier, seulement le coup sélectionné et celui survolé.
    const shown = picking() ? l.moves.filter((m, i) => i === pick || m.uci === hovered) : l.moves;
    // Le coup survolé en dernier, pour passer au-dessus des autres flèches.
    const saved = [...shown]
      .sort((a, b) => Number(a.uci === hovered) - Number(b.uci === hovered))
      .map((m) => arrow(m.uci, m.uci === hovered ? 'hover' : l.turn === side ? 'green' : 'blue'));
    const extra = best && !l.moves.some((m) => m.uci === best) ? [arrow(best, 'yellow')] : [];
    board.set({ drawable: { autoShapes: [...extra, ...saved] } });
  }

  async function saveLine() {
    try {
      const added = await api.addLine(side, moves);
      toast(`${plural(added, 'coup ajouté', 'coups ajoutés')}.`);
      load();
      return true;
    } catch (e) {
      report(e);
      return false;
    }
  }

  async function remove(l: Line, uci: string) {
    try {
      const removed = await api.countDelete(side, l.key, uci);
      const name = l.moves.find((m) => m.uci === uci)!.san;
      const rest = removed > 1 ? ` et ${plural(removed - 1, 'coup qui suit', 'coups qui suivent')}` : '';
      if (!confirm(`Supprimer ${name}${rest} ?`)) return;
      await api.deleteMove(side, l.key, uci);
      ahead = moves;
      load();
    } catch (e) {
      report(e);
    }
  }

  function openImport() {
    const d = $<HTMLDialogElement>('dialog', app);
    d.innerHTML = `
      <form method="dialog">
        <h2>Importer dans le répertoire des ${sideName(side)}</h2>
        <label>Fichier PGN<input type="file" name="file"></label>
        <label>ou colle le texte<textarea name="pgn" rows="6" spellcheck="false" placeholder="1. d4 d5 2. c4 e6 (2... c6) 3. Nc3"></textarea></label>
        <label class="setting">S’arrêter après le coup n°<input type="number" name="max" min="1" max="200" value="20" inputmode="numeric"></label>
        <p class="result" role="status"></p>
        <div class="row"><button class="primary" value="go">Importer</button><button value="close" formnovalidate>Fermer</button></div>
      </form>`;
    const form = $<HTMLFormElement>('form', d);
    const pgn = form.elements.namedItem('pgn') as HTMLTextAreaElement;
    const file = form.elements.namedItem('file') as HTMLInputElement;
    const max = form.elements.namedItem('max') as HTMLInputElement;
    const result = $('.result', d);
    form.onsubmit = async (e) => {
      const button = (e as SubmitEvent).submitter as HTMLButtonElement;
      if (button?.value === 'close') return;
      e.preventDefault();
      const text = file.files?.[0] ? await file.files[0].text() : pgn.value;
      if (!text.trim()) return void (result.textContent = 'Choisis un fichier ou colle un PGN.');
      button.disabled = true;
      result.textContent = 'Import en cours…';
      try {
        const r = await api.import(side, text, max.valueAsNumber);
        const out = [`${plural(r.added, 'coup ajouté', 'coups ajoutés')} depuis ${plural(r.games, 'partie')}, ${r.known} déjà connu${r.known > 1 ? 's' : ''}.`];
        if (r.truncated) out.push(`${plural(r.truncated, 'ligne coupée', 'lignes coupées')} après le coup ${max.value}.`);
        if (r.errors) out.push(`${plural(r.errors, 'ligne arrêtée', 'lignes arrêtées')} sur un coup illisible.`);
        if (r.skipped_games) out.push(`${plural(r.skipped_games, 'partie ignorée', 'parties ignorées')} : départ d’une autre position.`);
        if (r.ambiguous) out.push(`${plural(r.ambiguous, 'position')} avec plusieurs coups à toi : chacun sera accepté en révision.`);
        result.textContent = out.join(' ');
        load();
      } catch (err) {
        result.textContent = (err as Error).message;
      } finally {
        button.disabled = false;
      }
    };
    d.showModal();
  }

  load();
  return {
    leave: () => {
      alive = false;
      engine.leave();
    },
    // On ne redessine pas sous les doigts de quelqu'un qui écrit une note.
    refresh: () => void (document.activeElement?.tagName !== 'TEXTAREA' && load()),
    update: (parts) => {
      if (parts[0] !== 'repertoire' || (parts[1] !== 'white' && parts[1] !== 'black')) return false;
      const m = split(parts[2] ?? '');
      if (parts[1] !== side) {
        side = parts[1];
        line = null;
      }
      if (!m.every((x, i) => ahead[i] === x)) ahead = m;
      moves = m;
      load();
      return true;
    },
    key: (e) => {
      if (picking()) {
        const n = line!.moves.length;
        const act = {
          ArrowDown: () => choose((pick + 1) % n, true),
          ArrowUp: () => choose((pick + n - 1) % n, true),
          Enter: () => step('next'),
          Escape: stopPicking,
        }[e.key];
        if (act) {
          e.preventDefault();
          return act();
        }
      }
      const where = { ArrowLeft: 'back', ArrowRight: 'next', Home: 'start' }[e.key];
      if (where) {
        e.preventDefault();
        step(where);
      }
    },
  };
}
