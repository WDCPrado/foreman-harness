import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer, request, Server } from 'node:http';
import { isDeepStrictEqual } from 'node:util';

// Modelo de permisos (sin objetivo de optimización):
// Evento                           Decisión                 Llega al upstream
// Código actual, sin usar, <300 s   canjear → token           no
// Visita sin Accept JSON           visitar → sin token      no; conserva código
// Código inválido/usado/≥300 s      denegar                  no
// Nuevo pair                       invalida código anterior no
// API permitida + Basic correcto   autorizar                sí, sin credenciales
// Catálogo local vacío + Basic     local                    no
// API sin Basic correcto           denegar                  no, también loopback
// Shell/fs/pty/agentes/web-helper,
// rutas codificadas, otro proyecto,
// archivo/comando en prompt        denegar                  no
// Upgrade, aun autenticado         rechazar upgrade         no
// Los escenarios verifican además cada transición, el chat y el texto exactos.
function restriccionesMobile(decision, salida) {
  const errores = [];
  const exito = salida.status >= 200 && salida.status < 300;
  const rechazo = salida.status >= 400 && salida.status < 500;
  const token = typeof salida.body?.token === 'string' && salida.body.token.length > 0;
  if (decision === 'local' && !exito) errores.push('El catálogo local debe responder con éxito');
  if (decision === 'autorizar' && !exito) errores.push('La consulta autorizada debe responder con éxito');
  if (decision === 'canjear' && (!exito || !token)) errores.push('El canje válido debe entregar un token');
  if (decision === 'denegar' && !rechazo) errores.push('La petición prohibida debe rechazarse');
  if (decision === 'upgrade' && !(rechazo || (salida.status === null && salida.closed))) {
    errores.push('El upgrade debe rechazarse o cerrar la conexión');
  }
  if (decision !== 'canjear' && decision !== 'autorizar' && token) errores.push('El rechazo o la visita no deben entregar un token');
  if (salida.upgraded) errores.push('El móvil no permite upgrades');
  if (salida.forwarded !== (decision === 'autorizar' ? 1 : 0)) {
    errores.push(decision === 'autorizar' ? 'La consulta debe llegar una vez al upstream' : 'La petición debe detenerse antes del upstream');
  }
  return errores;
}

test('Modelo · el teléfono solo canjea códigos vigentes y consulta el chat con permiso', () => {
  if (!isDeepStrictEqual(restriccionesMobile('canjear', {
    status: 200, body: { token: 'token-manual' }, forwarded: 0,
  }), [])) throw new Error('Preparación inválida: un canje válido debe ser factible');
  if (!isDeepStrictEqual(restriccionesMobile('denegar', {
    status: 403, body: {}, forwarded: 0,
  }), [])) throw new Error('Preparación inválida: un rechazo local debe ser factible');
  if (!isDeepStrictEqual(restriccionesMobile('autorizar', {
    status: 200, body: { id: 'ses_abc' }, forwarded: 1,
  }), [])) throw new Error('Preparación inválida: consultar el chat debe ser factible');
  if (!isDeepStrictEqual(restriccionesMobile('local', {status:200, forwarded:0}), [])) throw new Error('Preparación inválida: lista local');
  if (!isDeepStrictEqual(restriccionesMobile('local', {status:200, forwarded:1}), [
    'La petición debe detenerse antes del upstream',
  ])) throw new Error('Preparación inválida: se consultó el host');
  if (!isDeepStrictEqual(restriccionesMobile('visitar', {
    status: 200, body: {}, forwarded: 0,
  }), [])) throw new Error('Preparación inválida: la visita no debe canjear el código');
  if (!isDeepStrictEqual(restriccionesMobile('upgrade', {
    status: null, closed: true, forwarded: 0,
  }), [])) throw new Error('Preparación inválida: cerrar un upgrade debe ser factible');
  if (!isDeepStrictEqual(restriccionesMobile('denegar', {
    status: 200, body: { token: 'filtrado' }, forwarded: 1,
  }), [
    'La petición prohibida debe rechazarse',
    'El rechazo o la visita no deben entregar un token',
    'La petición debe detenerse antes del upstream',
  ])) throw new Error('Preparación inválida: no se detectó el acceso prohibido');
  if (!isDeepStrictEqual(restriccionesMobile('canjear', {
    status: 200, body: {}, forwarded: 0,
  }), ['El canje válido debe entregar un token'])) throw new Error('Preparación inválida: no se detectó el token ausente');
  if (!isDeepStrictEqual(restriccionesMobile('upgrade', {
    status: 101, upgraded: true, forwarded: 1,
  }), [
    'El upgrade debe rechazarse o cerrar la conexión',
    'El móvil no permite upgrades',
    'La petición debe detenerse antes del upstream',
  ])) throw new Error('Preparación inválida: no se detectó el upgrade expuesto');
});

const moduleUrl = new URL('../adapters/opencode/mobile.mjs', import.meta.url);
const directory = process.cwd();
const respuestaUpstream = { id: 'ses_abc', title: 'Chat del escritorio', source: 'upstream-falso' };
const eventoUpstream = 'event: message\ndata: {"type":"session.updated","sessionID":"ses_abc"}\n\n';
const jsonAccept = { accept: 'application/json' };
const basic = (token, user = 'opencode') => ({ authorization: `Basic ${Buffer.from(`${user}:${token}`).toString('base64')}` });
const connectPath = (code) => `/auth/connect/${encodeURIComponent(code)}`;

async function listen(server) {
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  return server.address().port;
}

async function close(server) {
  if (!server.listening) return;
  await new Promise((resolve, reject) => {
    server.close((error) => error ? reject(error) : resolve());
    server.closeAllConnections();
  });
}

// http.request conserva el path sin normalizar %2f, puntos ni escapes.
function http(port, path, { method = 'GET', headers = {}, body, upgrade = false } = {}) {
  return new Promise((resolve, reject) => {
    const req = request({ hostname: '127.0.0.1', port, path, method, headers, agent: false }, (res) => {
      let text = '';
      res.setEncoding('utf8');
      res.on('data', (chunk) => { text += chunk; });
      res.on('error', reject);
      res.on('end', () => {
        let parsed;
        try { parsed = JSON.parse(text); } catch { /* Una visita puede responder HTML. */ }
        resolve({ status: res.statusCode, headers: res.headers, body: parsed, text, upgraded: false });
      });
    });
    req.on('upgrade', (res, socket) => {
      socket.destroy();
      resolve({ status: res.statusCode, upgraded: true });
    });
    req.on('error', (error) => {
      if (upgrade && error.code === 'ECONNRESET') resolve({ status: null, closed: true, upgraded: false });
      else reject(error);
    });
    req.setTimeout(3000, () => req.destroy(new Error(`No hubo respuesta para ${method} ${path}`)));
    req.end(body);
  });
}

async function fixture(t, permissionSession) {
  let mobile;
  try {
    mobile = await import(moduleUrl.href);
  } catch (error) {
    if (error.code === 'ERR_MODULE_NOT_FOUND' && error.url === moduleUrl.href) {
      assert.fail('Falta implementar adapters/opencode/mobile.mjs con createMobile({ upstream, directory, now })');
    }
    throw error;
  }
  assert.equal(typeof mobile.createMobile, 'function', 'El módulo debe exportar createMobile');
  const requests = [];
  const upstream = createServer((req, res) => {
    const received = { method: req.method, path: req.url, headers: req.headers, body: '' };
    requests.push(received);
    req.setEncoding('utf8');
    req.on('data', (chunk) => { received.body += chunk; });
    req.on('end', () => {
      if (req.url.split('?')[0] === '/api/event') {
        res.writeHead(200, { 'content-type': 'text/event-stream' });
        res.end(eventoUpstream);
      } else {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify(respuestaUpstream));
      }
    });
  });
  // Si un upgrade se filtra, el falso upstream lo acepta: el test debe detectarlo.
  upstream.on('upgrade', (req, socket) => {
    requests.push({ method: req.method, path: req.url, headers: req.headers, upgrade: true });
    socket.end('HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n');
  });
  t.after(() => close(upstream));
  const upstreamPort = await listen(upstream);
  let time = 1_700_000_000_123;
  const gateway = mobile.createMobile({ upstream: `http://127.0.0.1:${upstreamPort}`, directory, now: () => time, permissionSession });
  assert.ok(gateway.server instanceof Server, 'server debe ser un http.Server');
  assert.equal(gateway.server.listening, false, 'createMobile no debe abrir el puerto');
  assert.equal(typeof gateway.pair, 'function');
  t.after(() => close(gateway.server));
  const port = await listen(gateway.server);
  return {
    requests,
    pair() {
      const code = gateway.pair();
      assert.equal(typeof code, 'string', 'pair devuelve el código secreto');
      assert.ok(code.length > 0);
      return code;
    },
    advance(ms) { time += ms; },
    async ask(path, options) {
      const before = requests.length;
      const result = await http(port, path, options);
      return { ...result, forwarded: requests.length - before };
    },
  };
}

async function authorize(f) {
  const result = await f.ask(connectPath(f.pair()), { headers: jsonAccept });
  assert.deepEqual(restriccionesMobile('canjear', result), []);
  return result.body.token;
}

test('El teléfono canjea el código una vez y recibe únicamente su token', async (t) => {
  const f = await fixture(t);
  const code = f.pair();
  const redeemed = await f.ask(connectPath(code), { headers: jsonAccept });
  assert.deepEqual(restriccionesMobile('canjear', redeemed), []);
  assert.deepEqual(Object.keys(redeemed.body), ['token']);
  assert.notEqual(redeemed.body.token, code, 'El código de un uso no es la credencial del chat');
  assert.match(redeemed.headers['content-type'], /application\/json/);
  const repeated = await f.ask(connectPath(code), { headers: jsonAccept });
  assert.deepEqual(restriccionesMobile('denegar', repeated), []);
});

for (const accept of [undefined, 'text/html', '*/*']) {
  test(`Visitar el enlace con Accept ${accept ?? 'ausente'} no entrega token ni consume el código`, async (t) => {
    const f = await fixture(t);
    const code = f.pair();
    const visit = await f.ask(connectPath(code), { headers: accept ? { accept } : {} });
    assert.deepEqual(restriccionesMobile('visitar', visit), []);
    const redeemed = await f.ask(connectPath(code), { headers: jsonAccept });
    assert.deepEqual(restriccionesMobile('canjear', redeemed), []);
  });
}

test('Un código inventado no abre el chat ni consume el código real', async (t) => {
  const f = await fixture(t);
  const code = f.pair();
  const invalid = await f.ask(connectPath(`${code}-invalido`), { headers: jsonAccept });
  assert.deepEqual(restriccionesMobile('denegar', invalid), []);
  const redeemed = await f.ask(connectPath(code), { headers: jsonAccept });
  assert.deepEqual(restriccionesMobile('canjear', redeemed), []);
});

for (const elapsed of [299_999, 300_000, 300_001]) {
  test(`El código ${elapsed < 300_000 ? 'sigue vigente' : 'vence'} a los ${elapsed} ms desde su emisión`, async (t) => {
    const f = await fixture(t);
    const code = f.pair();
    f.advance(elapsed);
    const result = await f.ask(connectPath(code), { headers: jsonAccept });
    assert.deepEqual(restriccionesMobile(elapsed < 300_000 ? 'canjear' : 'denegar', result), []);
  });
}

test('Generar otro enlace invalida el anterior y da al nuevo sus propios 300 segundos', async (t) => {
  const f = await fixture(t);
  const first = f.pair();
  f.advance(299_999);
  const second = f.pair();
  const old = await f.ask(connectPath(first), { headers: jsonAccept });
  assert.deepEqual(restriccionesMobile('denegar', old), []);
  assert.notEqual(second, first);
  f.advance(299_999);
  const current = await f.ask(connectPath(second), { headers: jsonAccept });
  assert.deepEqual(restriccionesMobile('canjear', current), []);
});

test('Dos canjes simultáneos del mismo código entregan exactamente un token', async (t) => {
  const f = await fixture(t);
  const path = connectPath(f.pair());
  const results = await Promise.all([f.ask(path, { headers: jsonAccept }), f.ask(path, { headers: jsonAccept })]);
  const accepted = results.filter((r) => r.status >= 200 && r.status < 300);
  assert.deepEqual(restriccionesMobile('canjear', accepted[0] ?? { forwarded: 0 }), []);
  assert.equal(accepted.length, 1);
  const rejected = results.find((r) => r !== accepted[0]);
  assert.deepEqual(restriccionesMobile('denegar', rejected), []);
  assert.equal(f.requests.length, 0);
});

for (const path of ['/api/info', '/api/session', '/api/event']) {
  test(`Loopback no permite consultar ${path} sin autenticación`, async (t) => {
    const f = await fixture(t);
    const result = await f.ask(path);
    assert.deepEqual(restriccionesMobile('denegar', result), []);
  });

  test(`Basic opencode permite ${path} sin enviar la credencial al upstream`, async (t) => {
    const f = await fixture(t);
    const token = await authorize(f);
    const result = await f.ask(path, { headers: basic(token) });
    assert.deepEqual(restriccionesMobile('autorizar', result), []);
    const received = f.requests.at(-1);
    assert.equal(received.path.split('?')[0], path);
    assert.equal(received.headers.authorization, undefined);
    assert.equal(received.headers['proxy-authorization'], undefined);
    assert.ok(!JSON.stringify(received).includes(token), 'La credencial móvil no debe llegar al upstream');
    if (path === '/api/event') {
      assert.match(result.headers['content-type'], /text\/event-stream/);
      assert.equal(result.text, eventoUpstream);
    } else {
      assert.deepEqual(result.body, respuestaUpstream);
    }
  });
}

test('Un token incorrecto, otro usuario, Bearer o el propio código no autentican al teléfono', async (t) => {
  const f = await fixture(t);
  const code = f.pair();
  const redeemed = await f.ask(connectPath(code), { headers: jsonAccept });
  assert.deepEqual(restriccionesMobile('canjear', redeemed), []);
  const token = redeemed.body.token;
  for (const path of ['/api/info', '/api/session', '/api/event']) {
    for (const headers of [basic(`${token}-invalido`), basic(token, 'otro'), { authorization: `Bearer ${token}` }, basic(code)]) {
      const result = await f.ask(path, { headers });
      assert.deepEqual(restriccionesMobile('denegar', result), [], path);
    }
  }
  const valid = await f.ask('/api/info', { headers: basic(token) });
  assert.deepEqual(restriccionesMobile('autorizar', valid), []);
});

test('El teléfono consulta ses_abc y envía hola como texto al mismo chat del escritorio', async (t) => {
  const f = await fixture(t);
  const token = await authorize(f);
  const session = await f.ask('/api/session/ses_abc', { headers: basic(token) });
  assert.deepEqual(restriccionesMobile('autorizar', session), []);
  assert.deepEqual(session.body, respuestaUpstream);
  assert.equal(f.requests.at(-1).path.split('?')[0], '/api/session/ses_abc');
  const prompt = { parts: [{ type: 'text', text: 'hola' }] };
  const sent = await f.ask('/api/session/ses_abc/prompt', {
    method: 'POST', headers: { ...basic(token), 'content-type': 'application/json' }, body: JSON.stringify(prompt),
  });
  assert.deepEqual(restriccionesMobile('autorizar', sent), []);
  const received = f.requests.at(-1);
  assert.equal(received.method, 'POST');
  assert.equal(received.path.split('?')[0], '/api/session/ses_abc/prompt');
  assert.deepEqual(JSON.parse(received.body), { parts: [{ type: 'text', text: 'hola' }] });
  assert.equal(received.headers.authorization, undefined);
});

test('Consultar la carpeta del chat permite el mismo proyecto', async (t) => {
  const f = await fixture(t);
  const token = await authorize(f);
  const query = new URLSearchParams({ 'location[directory]': directory });
  const result = await f.ask(`/api/session?${query}`, { headers: basic(token) });
  assert.deepEqual(restriccionesMobile('autorizar', result), []);
});

test('El teléfono no puede cambiar location[directory] a un proyecto ajeno', async (t) => {
  const f = await fixture(t);
  const token = await authorize(f);
  for (const foreign of [`${directory}-ajeno`, '/tmp/otro-proyecto']) {
    for (const path of ['/api/info', '/api/session', '/api/event', '/api/session/ses_abc']) {
      const query = new URLSearchParams({ 'location[directory]': foreign });
      const result = await f.ask(`${path}?${query}`, { headers: basic(token) });
      assert.deepEqual(restriccionesMobile('denegar', result), [], `${path}: ${foreign}`);
    }
  }
});

const prohibited = [
  '/api/skill', '/api/shell', '/api/fs', '/api/fs/file?path=/etc/passwd', '/api/pty', '/api/pty/pty_abc',
  '/agents', '/api/agents', '/web-helper', '/api/web-helper',
  '/api/session/ses_abc/shell', '/session/ses_abc/shell',
  '/api/%73hell', '/api/%66s', '/api/%70ty', '/%61gents', '/web%2Dhelper',
  '/api/session/ses_abc/%73hell', '/api%2fshell', '/api/session/ses_abc%2fshell',
  '/api/%2573hell', '/api/session/ses_abc/%2e%2e/%2e%2e/shell',
  '/api/%69nfo', '/api/session/%73es_abc',
];

for (const method of ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS']) {
  test(`${method} de comandos, archivos, terminal, agentes o rutas codificadas nunca llega al upstream`, async (t) => {
    const f = await fixture(t);
    const token = await authorize(f);
    for (const path of prohibited) {
      if (method === 'GET' && ['/api/shell','/api/skill'].includes(path)) continue; // Solo listas vacías locales
      const result = await f.ask(path, { method, headers: basic(token) });
      assert.deepEqual(restriccionesMobile('denegar', result), [], `${method} ${path}`);
    }
    assert.equal(f.requests.length, 0);
  });
}

test('Un prompt sin autenticación no alcanza el chat aunque venga de loopback', async (t) => {
  const f = await fixture(t);
  const result = await f.ask('/api/session/ses_abc/prompt', {
    method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ parts: [{ type: 'text', text: 'hola' }] }),
  });
  assert.deepEqual(restriccionesMobile('denegar', result), []);
});

const forbiddenPrompts = [
  ['un archivo', { parts: [{ type: 'file', mime: 'text/plain', url: 'file:///tmp/archivo.txt' }] }],
  ['texto mezclado con un archivo', { parts: [{ type: 'text', text: 'hola' }, { type: 'file', mime: 'text/plain', url: 'data:text/plain,hola' }] }],
  ['una parte shell', { parts: [{ type: 'shell', command: 'echo hola' }] }],
  ['un comando en lugar de parts', { command: 'echo hola' }],
  ['un comando junto al texto', { parts: [{ type: 'text', text: 'hola' }], command: 'echo hola' }],
];

for (const [name, body] of forbiddenPrompts) {
  test(`El prompt del teléfono rechaza ${name} antes del upstream`, async (t) => {
    const f = await fixture(t);
    const token = await authorize(f);
    const result = await f.ask('/api/session/ses_abc/prompt', {
      method: 'POST', headers: { ...basic(token), 'content-type': 'application/json' }, body: JSON.stringify(body),
    });
    assert.deepEqual(restriccionesMobile('denegar', result), []);
  });
}

test('Un upgrade autenticado o anónimo se cierra o rechaza antes de tocar el upstream', async (t) => {
  const f = await fixture(t);
  const token = await authorize(f);
  for (const path of ['/api/info', '/api/event', '/api/pty/pty_abc', '/api/session/ses_abc']) {
    for (const auth of [{}, basic(token)]) {
      const result = await f.ask(path, {
        upgrade: true,
        headers: { ...auth, connection: 'Upgrade', upgrade: 'websocket', 'sec-websocket-version': '13', 'sec-websocket-key': 'dGhlIHNhbXBsZSBub25jZQ==' },
      });
      assert.deepEqual(restriccionesMobile('upgrade', result), [], path);
    }
  }
});

test('Un nuevo canje desconecta la credencial anterior sin cerrar el chat de la carpeta', async (t) => {
  const f = await fixture(t);
  const old = await authorize(f);
  const current = await authorize(f);
  const path = '/api/session/ses_abc';
  assert.deepEqual(restriccionesMobile('denegar', await f.ask(path, {headers: basic(old)})), []);
  assert.deepEqual(restriccionesMobile('autorizar', await f.ask(path, {headers: basic(current)})), []);
});

test('Una aprobación del teléfono solo responde al permiso del chat indicado', async (t) => {
  const f = await fixture(t, id => id === 'perm_1' ? 'ses_abc' : undefined);
  const token = await authorize(f);
  for (const [session, id, decision] of [
    ['ses_otro', 'perm_1', 'denegar'], ['ses_abc', 'perm_2', 'denegar'], ['ses_abc', 'perm_1', 'autorizar'],
  ]) {
    const result = await f.ask(`/api/session/${session}/permission/${id}/reply`, {
      method: 'POST', headers: {...basic(token), 'content-type': 'application/json'},
      body: JSON.stringify({decision: 'once'}),
    });
    assert.deepEqual(restriccionesMobile(decision, result), []);
  }
});

test('Al entrar desde el teléfono se admiten filtros de proyectos, conversaciones y eventos', async (t) => {
  const f = await fixture(t);
  const token = await authorize(f);
  for (const path of ['/api/project?archived=false', '/api/session?order=desc&limit=25&parentID=null',
    '/api/event?types=session.updated&types=session.created', '/api/model?types=chat']) {
    const result = await f.ask(path, { headers: basic(token) });
    assert.deepEqual(restriccionesMobile('autorizar', result), [], path);
  }
  for (const path of ['/api/project?directory=/tmp', '/api/project?archived=once', '/api/session?order=desc&order=asc']) {
    const result = await f.ask(path, { headers: basic(token) });
    assert.deepEqual(restriccionesMobile('denegar', result), [], path);
  }
});

test('Las consultas iniciales solo reciben listas vacías de shell y skills, sin acceso al host', async (t) => {
  const f = await fixture(t);
  const token = await authorize(f);
  for (const [path,data] of [['/api/skill',[]], ['/api/shell',[]], ['/api/vcs',{branch:{}}], ['/api/fs/list',[]]]) {
    const result = await f.ask(path, {headers:basic(token)});
    assert.deepEqual(restriccionesMobile('local', result), []);
    assert.deepEqual(result.body, {location:{directory},data});
    assert.equal(f.requests.length, 0);
    assert.equal((await f.ask(path)).status,401);
  }
});

test('El texto con metadata de OpenCode se acepta sin enviar los metadatos ni habilitar adjuntos', async (t) => {
  const f = await fixture(t);
  const token = await authorize(f);
  const send = data => f.ask('/api/session/ses_abc/prompt', {
    method:'POST', headers:{...basic(token),'content-type':'application/json'}, body:JSON.stringify(data),
  });
  const result = await send({text:'hola',metadata:{origin:'mobile'}});
  assert.deepEqual(restriccionesMobile('autorizar', result), []);
  assert.deepEqual(JSON.parse(f.requests[0].body), {text:'hola'});
  for (const extra of [{metadata:[]},{metadata:{},files:[{uri:'file:///etc/passwd'}]}]) {
    assert.deepEqual(restriccionesMobile('denegar', await send({text:'hola',...extra})), []);
  }
});

test('Canjear el QR en otro teléfono corta una consulta de historial todavía sin respuesta', async t => {
  const { createMobile } = await import(moduleUrl.href);
  const started = Promise.withResolvers();
  const upstream = createServer((_req, res) => started.resolve(res));
  const upstreamPort = await listen(upstream);
  t.after(() => close(upstream));
  const gateway = createMobile({upstream:'http://127.0.0.1:' + upstreamPort, directory});
  const port = await listen(gateway.server);
  t.after(() => close(gateway.server));
  const pair = () => http(port, connectPath(gateway.pair()), {headers:jsonAccept});
  const {body} = await pair();
  const pending = http(port, '/api/session/ses_abc/message', {headers:basic(body.token)});
  const rejected = assert.rejects(pending, {code:'ECONNRESET'});
  const held = await started.promise;
  assert.equal((await pair()).status, 200);
  held.end('[]');
  await rejected;
});
