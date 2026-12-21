import test from 'node:test';
import assert from 'node:assert/strict';
import { isDeepStrictEqual } from 'node:util';
import { createServer, request } from 'node:http';
import { mkdtemp, lstat, readdir, readFile, rm, mkdir, symlink } from 'node:fs/promises';
import { join } from 'node:path';

// Modelo de estados, sin objetivo de optimización:
// Evento                         Puerto             Basic anterior / nuevo
// Abrir sin emparejar             0                  rechazar
// Canjear QR escuchando           puerto TCP real    aceptar el entregado
// Recrear objeto y gateway       mismo puerto       aceptar el entregado
// Emitir otro QR sin canjear      mismo puerto       conservar anterior
// Canjear otro QR                mismo puerto       rechazar anterior / aceptar nuevo
// Revocar y volver a abrir        0                  rechazar anterior
// Reiniciar con QR sin usar       según pareja       rechazar ese QR
// Disco: directorios 0700, archivos 0600; nunca código QR ni token crudos.
// Abrir un directorio final symlink: rechazar sin modificar su destino.
function restriccionesPersistencia(esperado, salida) {
  const errores = [];
  if ('port' in esperado && salida.port !== esperado.port) errores.push('El puerto debe corresponder al emparejamiento guardado');
  const exito = salida.status >= 200 && salida.status < 300;
  const rechazo = salida.status >= 400 && salida.status < 500;
  if (esperado.access === true && !(exito && salida.forwarded === 1)) errores.push('La credencial vigente debe llegar una vez al chat');
  if (esperado.access === false && !(rechazo && salida.forwarded === 0)) errores.push('La credencial inválida debe detenerse antes del chat');
  const token = typeof salida.body?.token === 'string' && salida.body.token.length > 0;
  if (esperado.exchange === true && !(exito && token && salida.forwarded === 0)) errores.push('El QR vigente debe entregar una credencial sin llegar al chat');
  if (esperado.exchange === false && !(rechazo && !token && salida.forwarded === 0)) errores.push('El QR perdido al reiniciar no debe entregar una credencial');
  return errores;
}

function restriccionesPrivacidad(entries, secrets) {
  const errores = [];
  for (const entry of entries) {
    if (!['directory', 'file'].includes(entry.kind)) errores.push('El estado privado solo contiene archivos y directorios');
    if (entry.kind === 'directory' && entry.mode !== 0o700) errores.push('Cada directorio privado debe tener permisos 0700');
    if (entry.kind === 'file' && entry.mode !== 0o600) errores.push('Cada archivo privado debe tener permisos 0600');
    if (secrets.some(secret => entry.path.includes(secret) || entry.data?.includes(secret))) errores.push('El disco no debe contener códigos QR ni tokens crudos');
  }
  return errores;
}

test('Modelo · el emparejamiento conserva puerto y acceso hasta sustitución o revocación', () => {
  if (!isDeepStrictEqual(restriccionesPersistencia({ port: 43127, access: true }, {
    port: 43127, status: 200, forwarded: 1,
  }), [])) throw new Error('Preparación inválida: restauración resuelta a mano');
  if (!isDeepStrictEqual(restriccionesPersistencia({ port: 0, access: false }, {
    port: 0, status: 401, forwarded: 0,
  }), [])) throw new Error('Preparación inválida: revocación resuelta a mano');
  if (!isDeepStrictEqual(restriccionesPersistencia({ exchange: true }, {
    status: 200, body: { token: 'token-manual' }, forwarded: 0,
  }), [])) throw new Error('Preparación inválida: canje resuelto a mano');
  if (!isDeepStrictEqual(restriccionesPersistencia({ exchange: false }, {
    status: 403, body: {}, forwarded: 0,
  }), [])) throw new Error('Preparación inválida: QR perdido resuelto a mano');
  if (!isDeepStrictEqual(restriccionesPersistencia({ port: 43127, access: false, exchange: false }, {
    port: 0, status: 200, body: { token: 'token-manual' }, forwarded: 1,
  }), [
    'El puerto debe corresponder al emparejamiento guardado',
    'La credencial inválida debe detenerse antes del chat',
    'El QR perdido al reiniciar no debe entregar una credencial',
  ])) throw new Error('Preparación inválida: no detectó puerto perdido y acceso indebido');
  if (!isDeepStrictEqual(restriccionesPersistencia({ access: true, exchange: true }, {
    status: 403, forwarded: 0,
  }), [
    'La credencial vigente debe llegar una vez al chat',
    'El QR vigente debe entregar una credencial sin llegar al chat',
  ])) throw new Error('Preparación inválida: no detectó la pérdida del acceso vigente');
});

test('Modelo · el almacenamiento privado no expone secretos', () => {
  if (!isDeepStrictEqual(restriccionesPrivacidad([
    { path: '.', kind: 'directory', mode: 0o700 },
    { path: 'estado', kind: 'file', mode: 0o600, data: 'verificador-manual' },
  ], ['qr-manual', 'token-manual']), [])) throw new Error('Preparación inválida: almacenamiento resuelto a mano');
  if (!isDeepStrictEqual(restriccionesPrivacidad([
    { path: '.', kind: 'directory', mode: 0o755 },
    { path: 'qr-manual', kind: 'file', mode: 0o644, data: 'token-manual' },
    { path: 'enlace', kind: 'symlink', mode: 0o777 },
  ], ['qr-manual', 'token-manual']), [
    'Cada directorio privado debe tener permisos 0700',
    'Cada archivo privado debe tener permisos 0600',
    'El disco no debe contener códigos QR ni tokens crudos',
    'El estado privado solo contiene archivos y directorios',
  ])) throw new Error('Preparación inválida: no detectó permisos públicos, secretos o enlaces');
});

async function load(relative, name) {
  const url = new URL(relative, import.meta.url);
  let module;
  try { module = await import(url.href); }
  catch (error) {
    if (error.code === 'ERR_MODULE_NOT_FOUND' && error.url === url.href) assert.fail(`Falta implementar ${relative} con ${name}`);
    throw error;
  }
  assert.equal(typeof module[name], 'function', `Debe exportar ${name}`);
  return module[name];
}

async function listen(server, port = 0) {
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(port, '127.0.0.1', resolve);
  });
  return server.address().port;
}

async function close(server) {
  if (!server.listening) return;
  await new Promise((resolve, reject) => {
    server.close(error => error ? reject(error) : resolve());
    server.closeAllConnections();
  });
}

function http(port, path, headers = {}) {
  return new Promise((resolve, reject) => {
    const req = request({ hostname: '127.0.0.1', port, path, headers, agent: false }, res => {
      let text = '';
      res.setEncoding('utf8');
      res.on('data', chunk => { text += chunk; });
      res.on('error', reject);
      res.on('end', () => {
        let body;
        try { body = JSON.parse(text); } catch { /* El rechazo puede no ser JSON. */ }
        resolve({ status: res.statusCode, body });
      });
    });
    req.on('error', reject);
    req.setTimeout(2000, () => req.destroy(new Error('El gateway no respondió')));
    req.end();
  });
}

async function disk(directory, relative = '.') {
  const path = join(directory, relative);
  const stat = await lstat(path);
  const kind = stat.isDirectory() ? 'directory' : stat.isFile() ? 'file' : 'symlink';
  const entries = [{ path: relative, kind, mode: stat.mode & 0o7777,
    ...(kind === 'file' ? { data: await readFile(path, 'utf8') } : {}),
  }];
  if (kind === 'directory') {
    for (const name of await readdir(path)) entries.push(...await disk(directory, join(relative, name)));
  }
  return entries;
}

async function fixture(t) {
  const openDevice = await load('../adapters/opencode/device.mjs', 'openDevice');
  const createMobile = await load('../adapters/opencode/mobile.mjs', 'createMobile');
  const root = await mkdtemp('/tmp/fh037-persistence-');
  const directory = join(root, 'private');
  const servers = [];
  t.after(async () => {
    for (const server of servers.reverse()) await close(server);
    await rm(root, { recursive: true, force: true });
  });
  let forwarded = 0;
  const upstream = createServer((_req, res) => {
    forwarded++;
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end('{"id":"ses_prueba"}');
  });
  servers.push(upstream);
  const upstreamPort = await listen(upstream);
  return {
    root, directory, openDevice,
    async start() {
      const device = await openDevice(directory);
      const savedPort = device.port;
      const gateway = createMobile({ directory: root, upstream: `http://127.0.0.1:${upstreamPort}`, device });
      servers.push(gateway.server);
      const port = await listen(gateway.server, savedPort);
      return {
        device, gateway, port, savedPort,
        stop: () => close(gateway.server),
        async ask(path, headers) {
          const before = forwarded;
          return { ...await http(port, path, headers), forwarded: forwarded - before };
        },
      };
    },
  };
}

const basic = token => ({ authorization: `Basic ${Buffer.from(`opencode:${token}`).toString('base64')}` });
const connect = (gateway, code) => gateway.ask(`/auth/connect/${encodeURIComponent(code)}`, { accept: 'application/json' });
const access = (gateway, token) => gateway.ask('/api/info', basic(token));
async function pair(gateway, code = gateway.gateway.pair()) {
  const result = await connect(gateway, code);
  assert.deepEqual(restriccionesPersistencia({ exchange: true }, result), []);
  return result.body.token;
}

test('Recrear el dispositivo y el gateway desde disco restaura el puerto TCP y Basic', async t => {
  const f = await fixture(t);
  const first = await f.start();
  assert.deepEqual(restriccionesPersistencia({ port: 0 }, { port: first.device.port }), []);
  const token = await pair(first);
  assert.deepEqual(restriccionesPersistencia({ port: first.port, access: true }, {
    ...await access(first, token), port: first.device.port,
  }), []);
  await first.stop();
  const restored = await f.start();
  assert.notEqual(restored.device, first.device);
  assert.notEqual(restored.gateway, first.gateway);
  assert.deepEqual(restriccionesPersistencia({ port: first.port, access: true }, {
    ...await access(restored, token), port: restored.savedPort,
  }), []);
  assert.equal(restored.port, first.port);
  assert.deepEqual(restriccionesPersistencia({ access: false }, await restored.ask('/api/info')), []);
});

test('Emitir otro QR conserva Basic hasta canjearlo y la sustitución sobrevive al reinicio', async t => {
  const f = await fixture(t);
  const first = await f.start();
  const old = await pair(first);
  const code = first.gateway.pair();
  assert.deepEqual(restriccionesPersistencia({ access: true }, await access(first, old)), []);
  const current = await pair(first, code);
  assert.notEqual(current, old);
  assert.deepEqual(restriccionesPersistencia({ access: false }, await access(first, old)), []);
  assert.deepEqual(restriccionesPersistencia({ access: true }, await access(first, current)), []);
  await first.stop();
  const restored = await f.start();
  assert.deepEqual(restriccionesPersistencia({ port: first.port, access: true }, {
    ...await access(restored, current), port: restored.savedPort,
  }), []);
  assert.deepEqual(restriccionesPersistencia({ access: false }, await access(restored, old)), []);
});

test('Revocar cierra el acceso vigente y al reiniciar deja el dispositivo sin emparejar', async t => {
  const f = await fixture(t);
  const first = await f.start();
  const token = await pair(first);
  assert.deepEqual(restriccionesPersistencia({ access: true }, await access(first, token)), []);
  await first.device.revoke();
  const salida = { ...await access(first, token), port: first.device.port };
  assert.deepEqual(restriccionesPersistencia({ port: 0, access: false }, salida), []);
  await first.stop();
  const restored = await f.start();
  assert.deepEqual(restriccionesPersistencia({ port: 0, access: false }, {
    ...await access(restored, token), port: restored.savedPort,
  }), []);
});

for (const paired of [false, true]) {
  test(`Reiniciar descarta el QR sin usar ${paired ? 'y conserva la pareja anterior' : 'sin crear una pareja'}`, async t => {
    const f = await fixture(t);
    const first = await f.start();
    const token = paired ? await pair(first) : undefined;
    const code = first.gateway.pair();
    await first.stop();
    const restored = await f.start();
    assert.deepEqual(restriccionesPersistencia({ port: paired ? first.port : 0, exchange: false }, {
      ...await connect(restored, code), port: restored.savedPort,
    }), []);
    if (paired) assert.deepEqual(restriccionesPersistencia({ access: true }, await access(restored, token)), []);
    await pair(restored); // El QR perdido no impide emparejar con uno nuevo.
  });
}

test('El disco usa 0700 y 0600 sin guardar códigos QR ni tokens crudos', async t => {
  const f = await fixture(t);
  const first = await f.start();
  const secrets = [];
  const initial = await disk(f.directory);
  assert.deepEqual(restriccionesPrivacidad(initial, secrets), []);
  const check = async () => {
    const entries = await disk(f.directory);
    assert.deepEqual(restriccionesPrivacidad(entries, secrets), []);
    return entries;
  };
  for (let i = 0; i < 2; i++) {
    const code = first.gateway.pair();
    secrets.push(code);
    await check();
    secrets.push(await pair(first, code));
    assert.ok((await check()).some(entry => entry.kind === 'file'), 'El emparejamiento debe escribirse en disco');
  }
  await first.stop();
  const restored = await f.start();
  await check();
  await restored.device.revoke();
  await check();
});

test('Abrir un directorio final symlink se rechaza sin escribir en su destino', async t => {
  const f = await fixture(t);
  const target = join(f.root, 'target');
  const link = join(f.root, 'link');
  await mkdir(target, { mode: 0o700 });
  await symlink(target, link);
  const before = await disk(target);
  await assert.rejects(async () => { await f.openDevice(link); });
  assert.deepEqual(await disk(target), before);
  assert.equal((await lstat(link)).isSymbolicLink(), true);
});

test('Al reiniciar en mitad del segundo turno se conserva el primero solo en su proyecto original', async t => {
  const {historyStore} = await import('../adapters/opencode/history.mjs');
  const {authorized, projectIdentity} = await import('../adapters/opencode/projects.mjs');
  const {rename} = await import('node:fs/promises');
  const root = await mkdtemp('/tmp/fh037-history-');
  t.after(() => rm(root, {recursive:true, force:true}));
  const directory = join(root, 'repo');
  await mkdir(join(directory, '.git'), {recursive:true});
  const projects = {root, directories:[directory], identities:new Map([[directory, projectIdentity(directory)]])};
  const record = {
    session:{id:'ses_original', location:{directory}, time:{updated:1}},
    messages:['user','assistant','user','assistant'].map((role,id) => ({role,id})),
    busy:true, model:{}, backendName:'foreman',
  };
  const restored = [];
  const bridge = {state:{
    all:() => [record], partsOf:() => [],
    createSession() { const row = {}; restored.push(row); return row; },
  }};
  const open = () => historyStore(root, bridge, dir => authorized(projects, dir), projects.identities,
    () => 'project', m => ({type:m.role, id:m.id}));
  const save = open();
  save();
  open();
  assert.deepEqual(restored[0].history.map(m => m.id), [0,1]);
  await rename(directory, join(root, 'retirado'));
  await mkdir(join(directory, '.git'), {recursive:true});
  record.busy = false;
  save();
  projects.identities.set(directory, projectIdentity(directory));
  open();
  assert.equal(restored.length, 1);
  const archive = JSON.parse(await readFile(join(root, 'chats.json'), 'utf8'));
  assert.deepEqual(archive[0].messages.map(m => m.id), [0,1]);
});
