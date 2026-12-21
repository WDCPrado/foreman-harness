import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer, request } from 'node:http';
import { mkdtemp, mkdir, writeFile, symlink, rename, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, isAbsolute } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { createMobile } from '../adapters/opencode/mobile.mjs';

// Modelo sin optimización: tabla de decisión del contrato, no un recorrido del disco.
// Descubrir: .git directorio/archivo o package.json regular → incluir y cortar descenso.
// Contenedor → buscar dentro; raíz, ocultos, node_modules y enlaces → no incluir.
// HTTP autenticado: proyecto descubierto vigente → permitir. Listar todos los chats
// compartidos sin filtro, pero exigir un proyecto concreto para crear uno.
// Fuera, contenedor, enlace externo posterior, selectores contradictorios, fs/read y shell
// → rechazar antes del upstream. El catálogo admite archived=false sin fijar su respuesta.
function restriccionesProyectos(esperados, salida) {
  if (!Array.isArray(salida)) return ['El descubrimiento debe devolver un Array'];
  const errores = [];
  if (salida.some((ruta) => typeof ruta !== 'string' || !isAbsolute(ruta))) errores.push('Las raíces deben ser rutas absolutas');
  if (new Set(salida).size !== salida.length) errores.push('Cada proyecto debe aparecer una sola vez');
  if (!isDeepStrictEqual([...new Set(salida)].sort(), [...esperados].sort())) errores.push('Deben aparecer únicamente las raíces de proyectos permitidas');
  return errores;
}

function restriccionesAcceso({ permitir, directory }, { status, requests }) {
  const errores = [];
  if (permitir && !(status >= 200 && status < 300)) errores.push('La petición permitida debe responder con éxito');
  if (!permitir && !(status >= 400 && status < 500)) errores.push('La petición prohibida debe rechazarse');
  if (requests.length !== (permitir ? 1 : 0)) errores.push('Solo una petición permitida debe llegar una vez al upstream');
  if (permitir && directory && requests.length === 1) {
    const recibido = requests[0];
    const query = new URL(recibido.path, 'http://fixture.invalid').searchParams;
    const body = recibido.body ? JSON.parse(recibido.body) : {};
    const ubicaciones = [query.get('directory'), query.get('location[directory]'), body.location?.directory]
      .filter((valor) => valor !== null && valor !== undefined);
    if (!ubicaciones.length || ubicaciones.some((valor) => valor !== directory)) errores.push('El upstream debe recibir la ubicación elegida sin contradicciones');
  }
  return errores;
}

test('Modelo · solo se descubren las raíces admitidas, sin importar el orden', () => {
  const esperados = ['/Projects/equipo/uno', '/Projects/dos'];
  if (!isDeepStrictEqual(restriccionesProyectos(esperados, ['/Projects/dos', '/Projects/equipo/uno']), [])) throw new Error('Preparación inválida: dos raíces válidas');
  if (!isDeepStrictEqual(restriccionesProyectos(esperados, ['/Projects/dos', '/Projects']), [
    'Deben aparecer únicamente las raíces de proyectos permitidas',
  ])) throw new Error('Preparación inválida: raíz contenedora incluida y proyecto omitido');
});

test('Modelo · el permiso y la ubicación se conservan hasta el upstream', () => {
  const recibido = { path: '/api/session?directory=%2FProjects%2Fdos', body: '' };
  if (!isDeepStrictEqual(restriccionesAcceso({ permitir: true, directory: '/Projects/dos' }, { status: 200, requests: [recibido] }), [])) throw new Error('Preparación inválida: consulta autorizada');
  if (!isDeepStrictEqual(restriccionesAcceso({ permitir: false }, { status: 403, requests: [] }), [])) throw new Error('Preparación inválida: rechazo local');
  if (!isDeepStrictEqual(restriccionesAcceso({ permitir: false }, { status: 200, requests: [recibido] }), [
    'La petición prohibida debe rechazarse',
    'Solo una petición permitida debe llegar una vez al upstream',
  ])) throw new Error('Preparación inválida: petición prohibida transmitida');
  if (!isDeepStrictEqual(restriccionesAcceso({ permitir: true, directory: '/Projects/uno' }, { status: 200, requests: [recibido] }), [
    'El upstream debe recibir la ubicación elegida sin contradicciones',
  ])) throw new Error('Preparación inválida: ubicación equivocada');
});

async function arbol(t) {
  const temporal = await mkdtemp(join(tmpdir(), 'fh036-projects-'));
  t.after(() => rm(temporal, { recursive: true, force: true }));
  const root = join(temporal, 'Projects');
  await mkdir(root);
  return { temporal, root };
}

async function marcador(root, relativa, nombre = 'package.json', directorio = false) {
  const carpeta = join(root, relativa);
  await mkdir(carpeta, { recursive: true });
  if (directorio) await mkdir(join(carpeta, nombre));
  else await writeFile(join(carpeta, nombre), nombre === 'package.json' ? '{}' : 'gitdir: fixture\n');
  return carpeta;
}

async function descubrir(root) {
  // Importación diferida: un módulo aún ausente no impide ejecutar los modelos ni HTTP.
  const { discoverProjects } = await import('../adapters/opencode/projects.mjs');
  return discoverProjects(root);
}

for (const [nombre, marker, dir] of [
  ['directorio .git', '.git', true], ['archivo .git', '.git', false], ['package.json regular', 'package.json', false],
]) {
  test(`Un proyecto con ${nombre} se descubre dentro de varios contenedores`, async (t) => {
    const { root } = await arbol(t);
    const proyecto = await marcador(root, 'equipo/grupo/proyecto', marker, dir);
    const salida = await descubrir(root);
    assert.deepEqual(restriccionesProyectos([proyecto], salida), []);
  });
}

test('Descubrir un proyecto corta el descenso aunque contenga otros marcadores', async (t) => {
  const { root } = await arbol(t);
  const proyecto = await marcador(root, 'principal', '.git', true);
  await marcador(root, 'principal/paquetes/hijo');
  const salida = await descubrir(root);
  assert.deepEqual(restriccionesProyectos([proyecto], salida), []);
});

test('La raíz, los ocultos y node_modules no se ofrecen como proyectos', async (t) => {
  const { root } = await arbol(t);
  await writeFile(join(root, 'package.json'), '{}');
  const visible = await marcador(root, 'equipo/visible');
  await marcador(root, '.oculto/proyecto');
  await marcador(root, 'equipo/.privado/proyecto');
  await marcador(root, 'node_modules/dependencia');
  await marcador(root, 'equipo/node_modules/dependencia');
  const salida = await descubrir(root);
  assert.deepEqual(restriccionesProyectos([visible], salida), []);
});

test('Los enlaces a proyectos, contenedores o marcadores y package.json directorio no descubren proyectos', async (t) => {
  const { root, temporal } = await arbol(t);
  const externo = await marcador(temporal, 'externo');
  const visible = await marcador(root, 'visible');
  await symlink(externo, join(root, 'enlace-externo'));
  await symlink(visible, join(root, 'enlace-interno'));
  const contenedor = join(temporal, 'contenedor');
  await marcador(contenedor, 'hijo');
  await symlink(contenedor, join(root, 'enlace-contenedor'));
  await mkdir(join(root, 'marcador-enlazado'));
  await symlink(join(externo, 'package.json'), join(root, 'marcador-enlazado/package.json'));
  await mkdir(join(root, 'git-enlazado'));
  await symlink(externo, join(root, 'git-enlazado/.git'));
  await marcador(root, 'paquete-falso', 'package.json', true);
  const salida = await descubrir(root);
  assert.deepEqual(restriccionesProyectos([visible], salida), []);
});

async function escuchar(server) {
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  return server.address().port;
}

async function cerrar(server) {
  if (!server.listening) return;
  await new Promise((resolve, reject) => {
    server.close((error) => error ? reject(error) : resolve());
    server.closeAllConnections();
  });
}

function http(port, path, { method = 'GET', headers = {}, body } = {}) {
  return new Promise((resolve, reject) => {
    const req = request({ hostname: '127.0.0.1', port, path, method, headers, agent: false }, (res) => {
      let text = '';
      res.setEncoding('utf8');
      res.on('data', (chunk) => { text += chunk; });
      res.on('error', reject);
      res.on('end', () => resolve({ status: res.statusCode, body: text ? JSON.parse(text) : undefined }));
    });
    req.on('error', reject);
    req.setTimeout(3000, () => req.destroy(new Error('El fixture HTTP no respondió')));
    req.end(body);
  });
}

const basic = (token) => ({ authorization: `Basic ${Buffer.from(`opencode:${token}`).toString('base64')}` });

async function mobile(t, { legacy = false, descubrirAntes = false } = {}) {
  const { root, temporal } = await arbol(t);
  const defecto = await marcador(root, 'equipo/uno');
  const otro = await marcador(root, 'equipo/dos');
  const fuera = await marcador(temporal, 'fuera');
  // Lista resuelta a mano para que HTTP se pruebe aunque falte el descubridor.
  const directories = descubrirAntes ? await descubrir(root) : [defecto, otro];
  const requests = [];
  const upstream = createServer((req, res) => {
    const recibido = { method: req.method, path: req.url, body: '' };
    requests.push(recibido);
    req.setEncoding('utf8');
    req.on('data', (chunk) => { recibido.body += chunk; });
    req.on('end', () => {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end('{}');
    });
  });
  t.after(() => cerrar(upstream));
  const upstreamPort = await escuchar(upstream);
  const gateway = createMobile({
    upstream: `http://127.0.0.1:${upstreamPort}`, directory: defecto,
    ...(legacy ? {} : { projects: { root, directories } }),
    sessionDirectory: id => id === 'ses_dos' ? otro : undefined,
    projectId: dir => dir === otro ? 'proj_dos' : 'proj_uno',
  });
  t.after(() => cerrar(gateway.server));
  const port = await escuchar(gateway.server);
  const canje = await http(port, `/auth/connect/${encodeURIComponent(gateway.pair())}`, { headers: { accept: 'application/json' } });
  assert.equal(canje.status, 200, 'El canje real debe funcionar antes de probar permisos');
  assert.equal(typeof canje.body?.token, 'string');
  assert.equal(requests.length, 0, 'El canje se resuelve localmente');
  return {
    root, temporal, defecto, otro, fuera,
    async ask(path, { method = 'GET', body, headers = basic(canje.body.token) } = {}) {
      const inicio = requests.length;
      const salida = await http(port, path, {
        method, headers: { ...headers, ...(body === undefined ? {} : { 'content-type': 'application/json' }) },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
      return { ...salida, requests: requests.slice(inicio) };
    },
  };
}

test('El catálogo admite archived=false con autorización real', async (t) => {
  const f = await mobile(t);
  const salida = await f.ask('/api/project?archived=false');
  assert.deepEqual(restriccionesAcceso({ permitir: true }, salida), []);
  assert.equal(new URL(salida.requests[0].path, 'http://fixture.invalid').searchParams.get('archived'), 'false');
});

test('Consultar sesiones de otro proyecto permitido transmite la carpeta elegida', async (t) => {
  const f = await mobile(t);
  const salida = await f.ask(`/api/session?${new URLSearchParams({ directory: f.otro })}`);
  assert.deepEqual(restriccionesAcceso({ permitir: true, directory: f.otro }, salida), []);
});

test('Crear una sesión en otro proyecto permitido conserva location.directory', async (t) => {
  const f = await mobile(t);
  const salida = await f.ask('/api/session', { method: 'POST', body: { location: { directory: f.otro } } });
  assert.deepEqual(restriccionesAcceso({ permitir: true, directory: f.otro }, salida), []);
  assert.equal(JSON.parse(salida.requests[0].body).location.directory, f.otro);
});

test('Compartir una carpeta mantiene el filtro de esa carpeta', async (t) => {
  const f = await mobile(t, { legacy: true });
  const salida = await f.ask('/api/session');
  assert.deepEqual(restriccionesAcceso({ permitir: true, directory: f.defecto }, salida), []);
});

test('El teléfono lista los chats de todo el servidor si no elige un proyecto', async (t) => {
  const f = await mobile(t);
  const salida = await f.ask('/api/session?order=desc');
  assert.deepEqual(restriccionesAcceso({ permitir: true }, salida), []);
  assert.equal(salida.requests[0].path, '/api/session?order=desc');
});

test('Crear un chat desde el teléfono requiere elegir el proyecto cuando hay varios', async (t) => {
  const f = await mobile(t);
  const salida = await f.ask('/api/session', {method:'POST', body:{}});
  assert.deepEqual(restriccionesAcceso({ permitir: false }, salida), []);
});

test('Conocer un proyecto permitido no autoriza sin token válido', async (t) => {
  const f = await mobile(t);
  for (const headers of [{}, basic('token-inventado')]) {
    const salida = await f.ask(`/api/session?${new URLSearchParams({ directory: f.otro })}`, { headers });
    assert.deepEqual(restriccionesAcceso({ permitir: false }, salida), []);
  }
});

for (const destino of ['fuera', 'root', 'contenedor']) {
  test(`Una carpeta ${destino} no permite consultar ni crear sesiones y no llega al upstream`, async (t) => {
    const f = await mobile(t);
    const directory = destino === 'contenedor' ? join(f.root, 'equipo') : f[destino];
    const consulta = await f.ask(`/api/session?${new URLSearchParams({ directory })}`);
    assert.deepEqual(restriccionesAcceso({ permitir: false }, consulta), []);
    const creacion = await f.ask('/api/session', { method: 'POST', body: { location: { directory } } });
    assert.deepEqual(restriccionesAcceso({ permitir: false }, creacion), []);
  });
}

test('Un proyecto descubierto que luego se reemplaza por un enlace externo pierde el acceso', async (t) => {
  const f = await mobile(t, { descubrirAntes: true });
  const antes = await f.ask(`/api/session?${new URLSearchParams({ directory: f.otro })}`);
  assert.deepEqual(restriccionesAcceso({ permitir: true, directory: f.otro }, antes), []);
  await rename(f.otro, join(f.temporal, 'proyecto-retirado'));
  await symlink(f.fuera, f.otro);
  const consulta = await f.ask(`/api/session?${new URLSearchParams({ directory: f.otro })}`);
  assert.deepEqual(restriccionesAcceso({ permitir: false }, consulta), []);
  const creacion = await f.ask('/api/session', { method: 'POST', body: { location: { directory: f.otro } } });
  assert.deepEqual(restriccionesAcceso({ permitir: false }, creacion), []);
});

test('Dos proyectos permitidos contradictorios entre query y cuerpo se rechazan', async (t) => {
  const f = await mobile(t);
  for (const [query, body] of [[f.defecto, f.otro], [f.otro, f.defecto]]) {
    const salida = await f.ask(`/api/session?${new URLSearchParams({ directory: query })}`, {
      method: 'POST', body: { location: { directory: body } },
    });
    assert.deepEqual(restriccionesAcceso({ permitir: false }, salida), []);
  }
});

for (const [method, path] of [['GET', '/api/fs/read'], ['POST', '/api/shell']]) {
  test(`${method} ${path} sigue prohibido aunque el proyecto y el token estén permitidos`, async (t) => {
    const f = await mobile(t);
    const salida = await f.ask(`${path}?${new URLSearchParams({ directory: f.defecto })}`, { method });
    assert.deepEqual(restriccionesAcceso({ permitir: false }, salida), []);
  });
}

test('El selector navega por los contenedores sin leer archivos ni entregar el disco al conector', async (t) => {
  const f = await mobile(t);
  await writeFile(join(f.root,'privado.txt'), 'No publicar');
  const listar = (path) => f.ask('/api/fs/list?' + new URLSearchParams({path}));
  for (const [path, hijos] of [[f.root, ['equipo']], [join(f.root, 'equipo'), ['dos', 'uno']], [f.otro, []]]) {
    const res = await listar(path);
    assert.equal(res.status, 200);
    assert.deepEqual(res.body.data, hijos.map(name => ({path:name, type:'directory'})));
    assert.equal(res.requests.length, 0);
  }
  for (const path of [f.fuera, f.temporal, join(f.root, 'privado.txt'), '../fuera']) {
    assert.deepEqual(restriccionesAcceso({permitir:false}, await listar(path)), []);
  }
});

test('El chat pertenece al proyecto donde nació aunque el teléfono omita la carpeta', async (t) => {
  const f = await mobile(t);
  const enviar = path => f.ask(path, {method:'POST', body:{text:'/status'}});
  const url = '/api/session/ses_dos/prompt';
  assert.deepEqual(restriccionesAcceso({permitir:true, directory:f.otro}, await enviar(url)), []);
  for (const path of [url + '?' + new URLSearchParams({directory:f.defecto}), '/api/session/ses_ajeno/prompt']) {
    assert.deepEqual(restriccionesAcceso({permitir:false}, await enviar(path)), []);
  }
  assert.deepEqual(restriccionesAcceso({permitir:true, directory:f.otro}, await f.ask('/api/session?project=proj_dos')), []);
  const duplicado = await f.ask('/api/session', {method:'POST', body:{id:'ses_dos', location:{directory:f.otro}}});
  assert.deepEqual(restriccionesAcceso({permitir:false}, duplicado), []);
});

test('Retirar el primer proyecto no bloquea el listado de los demás ni cambia el destino de sus chats', async (t) => {
  const f = await mobile(t);
  await rename(f.defecto, join(f.temporal,'retirado'));
  for (const path of ['/api/session', '/api/project', '/api/session/ses_dos/message']) {
    assert.deepEqual(restriccionesAcceso({permitir:true}, await f.ask(path)), []);
  }
  assert.deepEqual(restriccionesAcceso({permitir:false}, await f.ask('/api/session/ses_dos/message?' + new URLSearchParams({directory:f.defecto}))), []);
});

test('Abrir una pestaña en OpenCode antes de crear el chat devuelve catálogos vacíos sin ejecutar nada', async (t) => {
  const f = await mobile(t);
  for (const path of ['/api/session/ses_nuevo/permission','/api/session/ses_nuevo/form',
    '/api/experimental/session/ses_nuevo/terminal','/api/experimental/job?sessionID=ses_nuevo&descendants=true']) {
    const res = await f.ask(path);
    assert.equal(res.status, 200, path);
    assert.deepEqual(res.body.data, []);
    assert.equal(res.requests.length, 0);
  }
  const goal = await f.ask('/api/rpc/opencode.goal/get',{method:'POST',body:{input:{sessionID:'ses_nuevo'}}});
  assert.equal(goal.status,200);
  assert.deepEqual(goal.body,{output:null});
  assert.equal(goal.requests.length,0);
  for (const path of ['/api/rpc/opencode.goal/set','/api/experimental/session/ses_nuevo/terminal']) {
    const res = await f.ask(path,{method:'POST',body:{}});
    assert.deepEqual(restriccionesAcceso({permitir:false}, res), []);
  }
});
