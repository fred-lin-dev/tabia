import { Chessground } from 'chessground';
import type { Api } from 'chessground/api';
import type { Config } from 'chessground/config';
import type { Dests, Key } from 'chessground/types';
import type { Side } from './api';

export const esc = (s: string) =>
  s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);


export const plural = (n: number, one: string, many = `${one}s`) =>
  `${n.toLocaleString('fr')} ${n < 2 ? one : many}`;

export const sideName = (s: Side) => (s === 'white' ? 'Blancs' : 'Noirs');

/** Un coup, prêt pour le HTML. Le caractère invisible évite de couper « O-O » au tiret. */
export const moveText = (s: string) => esc(s).replaceAll('-', '-\u2060');

/** « 1. d4 d5 2. c4 » */
export const moveNumber = (ply: number) => (ply % 2 === 0 ? `${ply / 2 + 1}.` : '');

export function $<T extends HTMLElement = HTMLElement>(sel: string, root: ParentNode = document): T {
  const el = root.querySelector<T>(sel);
  if (!el) throw new Error(`élément absent : ${sel}`);
  return el;
}

let toastTimer = 0;
export function toast(text: string) {
  const el = $('#toast');
  el.textContent = text;
  el.classList.add('on');
  clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => el.classList.remove('on'), 4000);
}

export const report = (e: unknown) => toast(e instanceof Error ? e.message : String(e));

export const squares = (uci: string): [Key, Key] => [uci.slice(0, 2) as Key, uci.slice(2, 4) as Key];
export const toDests = (d: Record<string, string[]>) => new Map(Object.entries(d)) as Dests;

export class Board {
  readonly cg: Api;
  onMove: (uci: string) => void = () => {};

  constructor(private el: HTMLElement) {
    this.cg = Chessground(el, {
      animation: { duration: 200 },
      movable: { free: false, events: { after: (from, to) => void this.moved(from, to) } },
      premovable: { enabled: false },
      drawable: { brushes: brushes },
    });
  }

  set(c: Config) {
    this.cg.set(c);
  }

  private async moved(from: Key, to: Key) {
    const piece = this.cg.state.pieces.get(to);
    const promotes = piece?.role === 'pawn' && (to[1] === '1' || to[1] === '8');
    this.onMove(from + to + (promotes ? await this.askPromotion(piece.color) : ''));
  }

  private askPromotion(color: Side): Promise<string> {
    return new Promise((resolve) => {
      const box = document.createElement('div');
      box.className = 'promotion cg-wrap';
      box.setAttribute('role', 'dialog');
      box.setAttribute('aria-label', 'Promotion');
      const roles = [['queen', 'q', 'Dame'], ['knight', 'n', 'Cavalier'], ['rook', 'r', 'Tour'], ['bishop', 'b', 'Fou']];
      for (const [role, letter, label] of roles) {
        const b = document.createElement('button');
        b.setAttribute('aria-label', label);
        b.innerHTML = `<piece class="${color} ${role}"></piece>`;
        b.onclick = () => {
          box.remove();
          resolve(letter);
        };
        box.append(b);
      }
      this.el.parentElement!.append(box);
      box.querySelector('button')!.focus();
    });
  }
}

/** Pastille ✓ ou ✗ dans le coin d'une case, là où se porte le regard. */
export const mark = (uci: string, good: boolean) => ({
  orig: squares(uci)[1],
  customSvg: {
    center: 'orig' as const,
    html: `<g class="mark"><circle cx="78" cy="22" r="21" fill="${good ? '#2e9e5b' : '#d33a3a'}" stroke="#fff" stroke-width="3"/>
      <path d="${good ? 'M68 23l7 7 13-15' : 'M70 14l16 16M86 14l-16 16'}" fill="none" stroke="#fff" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"/></g>`,
  },
});

const brush = (key: string, color: string) => ({ key, color, opacity: 0.85, lineWidth: 10 });
const brushes = {
  green: brush('g', '#2f7d5b'),
  red: brush('r', '#b5413a'),
  blue: brush('b', '#2b5876'),
  yellow: brush('y', '#b98a1d'),
  hover: { ...brush('h', '#d6336c'), opacity: 1, lineWidth: 12 },
};
