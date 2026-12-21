import { lstatSync, mkdirSync, readFileSync, realpathSync, renameSync, unlinkSync, writeFileSync } from 'node:fs';
import { randomUUID } from 'node:crypto';
import { join } from 'node:path';

export function readPrivate(path) {
  const info = lstatSync(path, {throwIfNoEntry:false});
  if (!info) return;
  if (!info.isFile() || info.uid !== process.getuid() || info.mode & 0o077) throw Error('El archivo de estado debe ser privado.');
  return JSON.parse(readFileSync(path, 'utf8'));
}

export function writePrivate(path, value) {
  const tmp = path + '.' + randomUUID();
  writeFileSync(tmp, JSON.stringify(value), {mode:0o600, flag:'wx', flush:true});
  renameSync(tmp, path);
}

export function openDevice(folder) {
  mkdirSync(folder, {recursive:true, mode:0o700});
  const info = lstatSync(folder);
  if (!info.isDirectory() || realpathSync(folder) !== folder || info.uid !== process.getuid() || info.mode & 0o077) {
    throw Error('Se requiere un directorio privado sin enlaces para vincular el teléfono.');
  }
  const path = join(folder, 'phone.json');
  let saved = readPrivate(path);
  if (saved !== undefined && (!Number.isInteger(saved?.port) || saved.port < 1024 || saved.port > 65535 ||
      typeof saved.digest !== 'string' || !/^[0-9a-f]{64}$/.test(saved.digest))) throw Error('Vinculación inválida.');
  return {
    get port() { return saved?.port ?? 0; },
    get digest() { return saved?.digest; },
    save(port, digest) {
      writePrivate(path, {port, digest});
      saved = {port, digest};
    },
    revoke() {
      if (saved) unlinkSync(path);
      saved = undefined;
    },
  };
}
