// El selector conoce raíces de proyectos. Nunca entrega un listado del disco al cliente.
import { lstatSync, readdirSync, realpathSync } from 'node:fs';
import { join, relative, resolve, sep } from 'node:path';

function marker(path) {
  const git = lstatSync(join(path, '.git'), {throwIfNoEntry: false});
  return git?.isDirectory() || git?.isFile() ||
    lstatSync(join(path, 'package.json'), {throwIfNoEntry: false})?.isFile();
}

export function discoverProjects(root) {
  const projects = [];
  const pending = [root];
  while (pending.length) {
    const path = pending.pop();
    try {
      if (realpathSync(path) !== path) continue;
      if (path !== root && marker(path)) {
        projects.push(path);
        continue;
      }
      for (const entry of readdirSync(path, {withFileTypes: true})) {
        if (!entry.isDirectory() || entry.name.startsWith('.') || entry.name === 'node_modules' ||
            /[\\\x00-\x1f\x7f]/.test(entry.name)) continue;
        pending.push(join(path, entry.name));
      }
    } catch {
      // Una carpeta inaccesible o retirada durante el recorrido no se ofrece.
    }
  }
  return projects.sort();
}

export function projectIdentity(path) {
  const info = lstatSync(path, {bigint:true, throwIfNoEntry:false});
  return info?.isDirectory() ? info.dev + '-' + info.ino : undefined;
}

export function authorized(projects, path) {
  if (!projects.directories.includes(path) || !path.startsWith(projects.root + sep)) return false;
  try {
    return realpathSync(path) === path && !!marker(path) &&
      (!projects.identities || projects.identities.get(path) === projectIdentity(path));
  } catch {
    return false;
  }
}

export function folders(projects, path) {
  const {root, directories} = projects;
  if (path.split(sep).includes('..')) return;
  const folder = resolve(root, path);
  if (folder !== root && !folder.startsWith(root + sep)) return;
  const names = new Set();
  for (const directory of directories) {
    if (directory.startsWith(folder + sep) && authorized(projects, directory)) {
      names.add(relative(folder, directory).split(sep)[0]);
    }
  }
  if (!names.size && folder !== root && !authorized(projects, folder)) return;
  return {location: {directory: folder}, data: [...names].sort().map(path => ({path, type: 'directory'}))};
}
