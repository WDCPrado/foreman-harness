import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { randomBytes } from 'node:crypto';
import { spawnSync } from 'node:child_process';

const app = 'md.obsidian.Obsidian';
const object = value => value !== null && typeof value === 'object' && !Array.isArray(value);
const warning = message => ({ status: 'warning', message, changed: false });

// Se inyectan únicamente los límites externos; las pruebas no usan HOME ni ejecutan aplicaciones reales.
export function createObsidian({ home = os.homedir(), env = process.env, run = (command, args) => spawnSync(command, args, { encoding: 'utf8', timeout: 120000, maxBuffer: 1024 * 1024 }) } = {}) {
  function execute(command, args) {
    const result = run(command, args);
    return { ...result, stdout: String(result.stdout ?? ''), ok: !result.error && result.status === 0 };
  }
  function directory(location, create = false) {
    const absolute = path.resolve(location);
    let current = path.parse(absolute).root;
    for (const part of absolute.slice(current.length).split(path.sep).filter(Boolean)) {
      current = path.join(current, part);
      let stat = fs.lstatSync(current, { throwIfNoEntry: false });
      if (!stat && create) {
        try { fs.mkdirSync(current, { mode: 0o700 }); } catch (error) { if (error.code !== 'EEXIST') throw error; }
        stat = fs.lstatSync(current);
      }
      if (stat?.isSymbolicLink()) throw Error('Ruta de Obsidian con enlace simbólico.');
      if (stat && !stat.isDirectory()) throw Error('Se esperaba un directorio de Obsidian.');
      if (!stat) return false;
    }
    return true;
  }
  function read(file) {
    if (!directory(path.dirname(file))) return { bytes: null, stat: null };
    const stat = fs.lstatSync(file, { throwIfNoEntry: false });
    if (!stat) return { bytes: null, stat: null };
    if (stat.isSymbolicLink()) throw Error('Registro de Obsidian simbólico no permitido.');
    if (!stat.isFile() || stat.nlink !== 1 || stat.uid !== process.getuid()) throw Error('Registro de Obsidian inseguro o de otro usuario.');
    const fd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK);
    try {
      const opened = fs.fstatSync(fd);
      if (opened.ino !== stat.ino || opened.dev !== stat.dev) throw Error('El registro de Obsidian cambió durante la lectura.');
      return { bytes: fs.readFileSync(fd), stat: opened };
    } finally { fs.closeSync(fd); }
  }
  function parse(bytes) {
    let data;
    try { data = bytes === null ? {} : JSON.parse(bytes.toString('utf8')); } catch { return null; }
    if (!object(data) || (data.vaults !== undefined && !object(data.vaults))) return null;
    return data;
  }
  function active() {
    const result = execute('ps', ['-u', String(process.getuid()), '-o', 'comm=,args=']);
    if (!result.ok) return warning('No se pudo comprobar si Obsidian está abierto. Reintenta cuando puedas consultar los procesos.');
    const running = result.stdout.split('\n').some(line => {
      const [name, executable = '', ...args] = line.trim().split(/\s+/);
      const binaries = [path.basename(name), path.basename(executable)];
      if (binaries.some(value => /^obsidian(?:[.-][\d.]+)?(?:\.AppImage)?$/i.test(value))) return true;
      return binaries.some(value => /^electron\d*$/i.test(value))
        && args.some(arg => /\/obsidian\/(?:resources\/)?app\.asar$/i.test(arg));
    });
    if (running) return warning('Cierra Obsidian y vuelve a ejecutar setup para registrar la bóveda.');
    return null;
  }
  function native() {
    for (const folder of (env.PATH ?? '').split(path.delimiter).filter(path.isAbsolute)) {
      for (const name of ['obsidian', 'Obsidian']) {
        const executable = path.join(folder, name);
        try { if (fs.statSync(executable).isFile()) { fs.accessSync(executable, fs.constants.X_OK); return executable; } }
        catch (error) { if (!['ENOENT', 'EACCES', 'ENOTDIR'].includes(error.code)) throw error; }
      }
    }
    return null;
  }
  function permission(dir) {
    const result = execute('flatpak', ['info', '--file-access=' + dir, app]);
    const allowed = result.ok && result.stdout.trim() === 'read-write';
    return allowed ? null : { ...warning('Concede a Obsidian acceso solo a esta bóveda y vuelve a ejecutar setup.'), retry: ['flatpak', 'override', '--user', `--filesystem=${dir}`, app] };
  }
  function same(before, after) {
    return before.bytes === null ? after.bytes === null : after.bytes !== null && before.stat.ino === after.stat.ino && before.stat.dev === after.stat.dev && before.stat.mode === after.stat.mode && before.stat.mtimeMs === after.stat.mtimeMs && before.bytes.equals(after.bytes);
  }
  function writeExclusive(file, bytes, mode) {
    const fd = fs.openSync(file, fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL | fs.constants.O_NOFOLLOW, mode);
    try { fs.fchmodSync(fd, mode); fs.writeFileSync(fd, bytes); fs.fsyncSync(fd); }
    catch (error) { fs.rmSync(file, { force:true }); throw error; }
    finally { fs.closeSync(fd); }
  }
  return function obsidian(mode, dir, apply = false) {
    if (mode === 'none') return { status: 'skipped', changed: false };
    if (!['existing', 'install'].includes(mode)) return { status: 'failed', message: 'Modo de Obsidian inválido.' };
    if (typeof dir !== 'string' || !path.isAbsolute(dir) || /[\0\r\n]/.test(dir)) return { status: 'failed', message: 'La bóveda requiere una ruta absoluta válida.' };
    dir = path.resolve(dir);
    if (!directory(dir)) return { status: 'failed', message: 'La carpeta de la bóveda no existe.' };
    const executable = native();
    let installed = false;
    let kind = executable ? 'native' : execute('flatpak', ['info', app]).ok ? 'flatpak' : null;
    if (!kind && mode === 'install' && apply) {
      const remotes = execute('flatpak', ['remotes', '--user', '--columns=name']);
      if (remotes.error?.code === 'ENOENT') return { status: 'failed', message: 'Falta Flatpak. Instálalo y configura Flathub para tu usuario o elige Markdown con fh setup --obsidian none.' };
      if (!remotes.ok || !remotes.stdout.split(/\r?\n/).includes('flathub')) return { status: 'failed', message: 'Falta flathub entre los remotos de usuario. Configúralo y reintenta.' };
      const install = execute('flatpak', ['install', '--user', '--noninteractive', '--assumeyes', 'flathub', app]);
      if (!install.ok || !execute('flatpak', ['info', app]).ok) return { status: 'failed', message: 'No se pudo instalar o confirmar Obsidian mediante Flatpak.' };
      kind = 'flatpak';
      installed = true;
    }
    if (!kind) return warning('Obsidian no está disponible. Instálalo o elige install al ejecutar setup.');
    const config = kind === 'native'
      ? path.join(env.XDG_CONFIG_HOME && path.isAbsolute(env.XDG_CONFIG_HOME) ? env.XDG_CONFIG_HOME : path.join(home, '.config'), 'obsidian/obsidian.json')
      : path.join(home, '.var/app', app, 'config/obsidian/obsidian.json');
    const configDir = path.dirname(config);
    if (dir === configDir || dir.startsWith(configDir + path.sep) || configDir.startsWith(dir + path.sep)) return { status: 'failed', message: 'La bóveda y la configuración global de Obsidian deben estar separadas.' };
    const detail = { kind, config, dir, installed, ...(executable ? { executable } : {}) };
    const before = read(config);
    const data = parse(before.bytes);
    if (!data) return { ...detail, status: 'failed', message: 'El registro de Obsidian no tiene un objeto JSON con vaults válido; no se modificó.' };
    const findVault = registry => Object.entries(registry.vaults ?? {}).find(([, value]) =>
      object(value) && typeof value.path === 'string' && path.isAbsolute(value.path) && path.resolve(value.path) === dir);
    const found = findVault(data);
    const access = kind === 'flatpak' ? permission(dir) : null;
    if (access) return { ...detail, ...access, registered: Boolean(found) };
    if (!apply && !found) return { ...detail, ...warning('La bóveda todavía no está registrada. Ejecuta setup para registrarla.'), registered: false };
    if (found) return { ...detail, status: 'ok', registered: true, changed: false, vaultId: found[0] };
    const busy = active();
    if (busy) return { ...detail, ...busy };
    directory(path.dirname(config), true);
    const lock = config + '.foreman.lock';
    let lockFd;
    try { lockFd = fs.openSync(lock, fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL | fs.constants.O_NOFOLLOW, 0o600); }
    catch (error) {
      if (error.code === 'EEXIST') return { ...detail, ...warning('Otra ejecución está registrando Obsidian. Reintenta al terminar; si fue interrumpida, revisa y retira el archivo .foreman.lock.') };
      throw error;
    }
    let temp;
    try {
      // Releer bajo el lock conserva cambios que llegaron desde la inspección inicial.
      const current = read(config);
      const latest = parse(current.bytes);
      if (!latest) return { ...detail, status: 'failed', message: 'El registro cambió a un JSON inválido; no se modificó.' };
      const existing = findVault(latest);
      if (existing) return { ...detail, status: 'ok', registered: true, changed: false, vaultId: existing[0] };
      const busy = active();
      if (busy) return { ...detail, ...busy };
      let id;
      do { id = randomBytes(8).toString('hex'); } while (Object.hasOwn(latest.vaults ?? {}, id));
      latest.vaults = { ...latest.vaults, [id]: { path: dir, ts: Date.now() } };
      const token = randomBytes(12).toString('hex');
      const mode = current.stat ? current.stat.mode & 0o777 : 0o600;
      const backup = current.bytes === null ? null : `${config}.backup-${token}`;
      if (backup) writeExclusive(backup, current.bytes, mode);
      const candidate = `${config}.tmp-${token}`;
      writeExclusive(candidate, JSON.stringify(latest, null, 2) + '\n', mode);
      temp = candidate;
      const finalBusy = active();
      if (finalBusy) return { ...detail, ...finalBusy, backup };
      if (!same(current, read(config))) return { ...detail, ...warning('El registro cambió durante la escritura. Reintenta con Obsidian cerrado.'), backup };
      fs.renameSync(temp, config); temp = undefined;
      const parent = fs.openSync(path.dirname(config), fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW);
      try { fs.fsyncSync(parent); } finally { fs.closeSync(parent); }
      return { ...detail, status: 'ok', registered: true, changed: true, vaultId: id, backup };
    } finally {
      try { if (temp) fs.rmSync(temp, { force:true }); }
      finally { try { fs.closeSync(lockFd); } finally { fs.unlinkSync(lock); } }
    }
  };
}

export function obsidian(mode, dir, apply = false) {
  return createObsidian()(mode, dir, apply);
}
