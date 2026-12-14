import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createObsidian } from '../lib/obsidian.mjs';

function fixture(t, { native = true, flatpak = false, running = false, remote = true, installedAfter = true, permissions = '' } = {}) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-obsidian-'));
  t.after(() => fs.rmSync(home, { recursive: true, force: true }));
  const bin = path.join(home, 'bin'); fs.mkdirSync(bin);
  if (native) { fs.writeFileSync(path.join(bin, 'obsidian'), ''); fs.chmodSync(path.join(bin, 'obsidian'), 0o700); }
  const dir = path.join(home, '.local/share/foreman/brain'); fs.mkdirSync(dir, { recursive: true });
  const calls = []; let installed = flatpak;
  const run = (command, args) => {
    calls.push([command, args]);
    if (command === 'ps') return { status: 0, stdout: running ? 'obsidian /opt/Obsidian/obsidian' : 'node tests' };
    if (args[0] === 'info' && args.includes('--file-access=' + dir)) return { status: 0, stdout: permissions };
    if (args[0] === 'info') return { status: installed ? 0 : 1, stdout: '' };
    if (args[0] === 'remotes') return { status: 0, stdout: remote ? 'flathub\n' : '' };
    if (args[0] === 'install') { installed = installedAfter; return { status: 0, stdout: '' }; }
    return { status: 1, stdout: '' };
  };
  return { home, dir, calls, file: path.join(home, '.config/obsidian/obsidian.json'), obsidian: createObsidian({ home, env: { PATH: bin }, run }) };
}
function write(file, data, mode = 0o640) { fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, data, { mode }); }

test('none no inspecciona ni valida la ruta', () => {
  const obsidian = createObsidian({ run() { throw Error('No ejecutar'); } });
  assert.equal(obsidian('none', null, true).status, 'skipped');
});
test('doctor detecta nativo sin crear configuración ni modificar vault', t => {
  const f = fixture(t); const before = fs.statSync(f.dir).mtimeMs;
  const result = f.obsidian('existing', f.dir); assert.equal(result.status, 'warning'); assert.equal(result.registered, false);
  assert.equal(fs.existsSync(f.file), false); assert.equal(fs.statSync(f.dir).mtimeMs, before);
});
test('registra, conserva campos y permisos, respalda bytes y reintenta sin escribir', t => {
  const f = fixture(t); const original = '{"vaults":{"aaaaaaaaaaaaaaaa":{"path":"/otra","ts":7}},"theme":"dark"}\n';
  write(f.file, original);
  const first = f.obsidian('existing', f.dir, true); assert.equal(first.status, 'ok'); assert.equal(first.registered, true);
  assert.equal(fs.readFileSync(first.backup, 'utf8'), original);
  assert.equal(fs.statSync(f.file).mode & 0o777, 0o640);
  const data = JSON.parse(fs.readFileSync(f.file)); assert.equal(data.theme, 'dark'); assert.equal(data.vaults.aaaaaaaaaaaaaaaa.ts, 7);
  const id = Object.keys(data.vaults).find(id => data.vaults[id].path === f.dir); assert.match(id, /^[a-f0-9]{16}$/);
  const before = fs.readFileSync(f.file, 'utf8'); const second = f.obsidian('existing', f.dir, true);
  assert.equal(second.changed, false); assert.equal(fs.readFileSync(f.file, 'utf8'), before);
});
test('existing ausente y doctor install nunca instalan', t => {
  const f = fixture(t, { native: false });
  assert.equal(f.obsidian('existing', f.dir, true).status, 'warning');
  assert.equal(f.obsidian('install', f.dir).status, 'warning');
  assert.equal(f.calls.some(([, args]) => args[0] === 'install'), false);
});
test('instala solo con flathub existente y verifica disponibilidad posterior', t => {
  const f = fixture(t, { native: false, installedAfter: false });
  assert.equal(f.obsidian('install', f.dir, true).status, 'failed');
  assert.deepEqual(f.calls.find(([, args]) => args[0] === 'install'), ['flatpak', ['install', '--user', '--noninteractive', '--assumeyes', 'flathub', 'md.obsidian.Obsidian']]);
  const other = fixture(t, { native: false, remote: false });
  assert.equal(other.obsidian('install', other.dir, true).status, 'failed');
  assert.equal(other.calls.some(([, args]) => args[0] === 'install'), false);
});
test('flatpak con vault oculto informa permiso limitado y no escribe', t => {
  const f = fixture(t, { native: false, flatpak: true }); const result = f.obsidian('existing', f.dir, true);
  assert.equal(result.status, 'warning'); assert.deepEqual(result.retry, ['flatpak', 'override', '--user', `--filesystem=${f.dir}`, 'md.obsidian.Obsidian']);
  assert.equal(fs.existsSync(path.join(f.home, '.var')), false);
});
test('flatpak con permiso exacto usa su configuración propia', t => {
  const f = fixture(t, { native: false, flatpak: true });
  // El mock concede acceso explícito al vault, sin cambiar permisos reales.
  const obsidian = createObsidian({ home: f.home, env: { PATH: path.join(f.home, 'bin') }, run(command, args) {
    if (command === 'ps') return { status: 0, stdout: '' };
    return { status: 0, stdout: args.includes('--file-access=' + f.dir) ? 'read-write\n' : '' };
  } });
  const result = obsidian('existing', f.dir, true); assert.equal(result.status, 'ok');
  assert.equal(result.config, path.join(f.home, '.var/app/md.obsidian.Obsidian/config/obsidian/obsidian.json'));
});
test('Obsidian abierto bloquea cambios y explica reintento', t => {
  const f = fixture(t, { running: true }); const result = f.obsidian('existing', f.dir, true);
  assert.equal(result.status, 'warning'); assert.match(result.message, /[Cc]ierra/); assert.equal(fs.existsSync(f.file), false);
});
test('JSON inválido y enlaces no se sobrescriben', t => {
  const f = fixture(t); write(f.file, '{'); assert.equal(f.obsidian('existing', f.dir, true).status, 'failed'); assert.equal(fs.readFileSync(f.file, 'utf8'), '{');
  fs.unlinkSync(f.file); const target = path.join(f.home, 'target'); write(target, '{}'); fs.symlinkSync(target, f.file);
  assert.throws(() => f.obsidian('existing', f.dir, true), /simbólico/); assert.equal(fs.readFileSync(target, 'utf8'), '{}');
});
test('otro escritor con lock conserva registro y pide reintento', t => {
  const f = fixture(t); write(f.file + '.foreman.lock', 'otro proceso');
  assert.equal(f.obsidian('existing', f.dir, true).status, 'warning'); assert.equal(fs.existsSync(f.file), false);
});

test('rechaza una bóveda dentro de la configuración global', t => {
  const f = fixture(t); const dir = path.dirname(f.file); fs.mkdirSync(dir, { recursive: true });
  assert.equal(f.obsidian('existing', dir, true).status, 'failed');
  const nested = path.join(dir, 'brain'); fs.mkdirSync(nested);
  assert.equal(f.obsidian('existing', nested, true).status, 'failed');
  assert.equal(fs.existsSync(f.file), false);
});
test('respeta XDG_CONFIG_HOME y doctor reconoce un registro existente', t => {
  const f = fixture(t); const xdg = path.join(f.home, 'xdg'); const file = path.join(xdg, 'obsidian/obsidian.json');
  write(file, JSON.stringify({ vaults: { abcdef0123456789: { path: f.dir, ts: 4, open: true } } }));
  const obsidian = createObsidian({ home: f.home, env: { PATH: path.join(f.home, 'bin'), XDG_CONFIG_HOME: xdg }, run() { throw Error('No se necesitan comandos'); } });
  const before = fs.readFileSync(file, 'utf8'); const result = obsidian('existing', f.dir);
  assert.equal(result.status, 'ok'); assert.equal(result.registered, true); assert.equal(fs.readFileSync(file, 'utf8'), before);
});
test('detecta escritura ajena durante registro y conserva su contenido', t => {
  const f = fixture(t); write(f.file, '{}'); let probes = 0;
  const obsidian = createObsidian({ home: f.home, env: { PATH: path.join(f.home, 'bin') }, run() {
    probes++;
    if (probes === 2) fs.writeFileSync(f.file, '{"foreign":true}');
    return { status: 0, stdout: '' };
  } });
  const result = obsidian('existing', f.dir, true); assert.equal(result.status, 'warning');
  assert.equal(fs.readFileSync(f.file, 'utf8'), '{"foreign":true}');
  assert.equal(fs.existsSync(f.file + '.foreman.lock'), false);
  assert.equal(fs.readdirSync(path.dirname(f.file)).some(name => name.includes('.tmp-')), false);
});
test('confirma instalación nueva y no repite instalación al reintentar', t => {
  const f = fixture(t, { native: false });
  const first = f.obsidian('install', f.dir, true); assert.equal(first.installed, true);
  assert.equal(f.obsidian('install', f.dir, true).installed, false);
  assert.equal(f.calls.filter(([, args]) => args[0] === 'install').length, 1);
});

test('Flatpak exige acceso efectivo de escritura incluso cuando se puede leer', t => {
  for (const permissions of ['read-only','hidden']) {
    const f = fixture(t,{native:false, flatpak:true, permissions})
    assert.equal(f.obsidian('existing',f.dir,true).status,'warning')
    assert.ok(f.calls.some(([,args])=>args.includes('--file-access=' + f.dir)))
    assert.equal(fs.existsSync(path.join(f.home,'.var')),false)
  }
})

test('normaliza rutas registradas y no confunde un editor de la configuración con Obsidian', t => {
  const f = fixture(t)
  const run = () => ({status:0, stdout:'nvim nvim ' + f.file})
  const setup = createObsidian({home:f.home,env:{PATH:path.join(f.home,'bin')},run})
  assert.equal(setup('existing',f.dir,true).changed,true)
  write(f.file,JSON.stringify({vaults:{anterior:{path:f.dir+'/'}}}))
  assert.equal(setup('existing',f.dir,true).vaultId,'anterior')
  assert.equal(Object.keys(JSON.parse(fs.readFileSync(f.file)).vaults).length,1)
})

test('un fallo al crear el temporal preserva el registro y libera el bloqueo', t => {
  const f = fixture(t)
  write(f.file,'{}')
  const open = fs.openSync
  t.mock.method(fs,'openSync',(file,...args)=>{
    if (String(file).includes('obsidian.json.tmp-')) throw Error('ENOSPC')
    return open(file,...args)
  })
  assert.throws(()=>f.obsidian('existing',f.dir,true),/ENOSPC/)
  assert.equal(fs.existsSync(f.file+'.foreman.lock'),false)
  assert.equal(fs.readFileSync(f.file,'utf8'),'{}')
})

test('detecta Obsidian abierto a través del ejecutable de Electron', t => {
  const f = fixture(t)
  const run = () => ({status:0,stdout:'electron43 /usr/bin/electron43 /usr/lib/obsidian/app.asar --flag'})
  const setup = createObsidian({home:f.home,env:{PATH:path.join(f.home,'bin')},run})
  assert.equal(setup('existing',f.dir,true).status,'warning')
  assert.equal(fs.existsSync(f.file),false)
})
