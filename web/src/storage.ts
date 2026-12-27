// Stockage sur l'appareil. IndexedDB garde les mêmes fichiers que le dépôt de synchro.
import type { CoreFile } from './api';

let db: Promise<IDBDatabase> | null = null;

function open() {
  db ??= new Promise((resolve, reject) => {
    const r = indexedDB.open('tabia', 1);
    r.onupgradeneeded = () => r.result.createObjectStore('files');
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(new Error('Le navigateur refuse d’enregistrer sur cet appareil.'));
  });
  return db;
}

export async function readFiles(): Promise<CoreFile[]> {
  const files = (await open()).transaction('files').objectStore('files');
  return new Promise((resolve, reject) => {
    const [keys, values] = [files.getAllKeys(), files.getAll()];
    values.onsuccess = () => resolve(keys.result.map((k, i) => ({ path: String(k), text: values.result[i] })));
    values.onerror = () => reject(values.error);
  });
}

/**
 * Écrit `files`. Dans la même transaction, `merge` reçoit d'abord les versions
 * déjà présentes, au cas où un autre onglet les aurait modifiées.
 */
export async function writeFiles(files: CoreFile[], merge: (theirs: CoreFile[]) => CoreFile[]) {
  const tx = (await open()).transaction('files', 'readwrite');
  const box = tx.objectStore('files');
  const theirs: CoreFile[] = [];
  let left = files.length;
  for (const { path } of files) {
    const r = box.get(path);
    r.onsuccess = () => {
      if (typeof r.result === 'string') theirs.push({ path, text: r.result });
      if (--left === 0) for (const f of merge(theirs)) box.put(f.text, f.path);
    };
  }
  return new Promise<void>((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onabort = tx.onerror = () => reject(new Error('Enregistrement impossible : la mémoire du navigateur est peut-être pleine.'));
  });
}
