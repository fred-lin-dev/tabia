import { createHash } from 'node:crypto';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

/** Écrit sw.js une fois tous les fichiers connus. Sa version dépend de leur contenu. */
function serviceWorker() {
  return {
    name: 'service-worker',
    apply: 'build',
    closeBundle() {
      const dist = join(import.meta.dirname, 'dist');
      const files = readdirSync(dist, { recursive: true, withFileTypes: true })
        .filter((f) => f.isFile() && f.name !== 'sw.js')
        .map((f) => join(f.parentPath, f.name).slice(dist.length + 1).replaceAll('\\', '/'))
        .sort();
      const hash = createHash('sha256');
      for (const f of files) hash.update(f).update(readFileSync(join(dist, f)));
      const source = readFileSync(join(import.meta.dirname, 'sw.template.js'), 'utf8');
      writeFileSync(
        join(dist, 'sw.js'),
        source.replace('__VERSION__', hash.digest('hex').slice(0, 12)).replace('__FILES__', JSON.stringify(files)),
      );
    },
  };
}

// Chemins relatifs : l'application marche sous /tabia/ sur GitHub Pages.
export default { base: './', build: { assetsInlineLimit: 0 }, plugins: [serviceWorker()] };
