// node --test tests/opencode_lists.mjs
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { mkdirSync, symlinkSync, mkdtempSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { keepChats } from '../adapters/opencode/chats.mjs';
import { claudeServers, codexServers, install, skills } from '../adapters/opencode/lists.mjs';

function carpeta(t) {
  const dir = mkdtempSync(join(tmpdir(), 'fh-listas-'));
  t.after(() => rmSync(dir, {recursive: true}));
  return dir;
}

const resumen = lista => lista.map(({name, reason, status}) => [name, status.status, reason].filter(Boolean));

test('interpreta el estado que informa cada CLI', () => {
  assert.deepEqual(resumen(claudeServers(`Checking MCP server health…

claude.ai Canva: https://a.test/mcp - ! Needs authentication
plugin:linear:linear: https://b.test/mcp (HTTP) - ✔ Connected
aws: uvx x@latest https://c.test --meta A=b - ✘ Failed to connect — -32603: sin credenciales
local: orden - con guion - - Not checked (folder not trusted; run \`claude\` here)
`)), [['claude.ai Canva', 'disabled', 'sin sesión'], ['plugin:linear:linear', 'connected'],
    ['aws', 'disabled', 'falló'], ['local', 'disabled', 'carpeta sin confianza']]);
  assert.deepEqual(resumen(codexServers([
    {name: 'a', authStatus: 'oAuth', serverInfo: {}},
    {name: 'b', authStatus: 'notLoggedIn'},
    {name: 'c', authStatus: 'unsupported', toolsError: 'x'},
    {name: 'd', authStatus: 'unsupported'},
  ])), [['a', 'connected'], ['b', 'disabled', 'sin sesión'], ['c', 'disabled', 'falló'], ['d', 'disabled']]);
});

test('separa las listas por CLI, consulta una vez y respeta el rechazo del puente', async t => {
  const avisos = [];
  let consultas = 0, soltar;
  class Puente {
    options = {directory: '/a'};
    hub = {emit: aviso => avisos.push(aviso)};
    handle(req, res) {
      res.writeHead(req.headers.clave ? 200 : 401);
      res.end(JSON.stringify({location: {directory: '/a'}, data: []}));
    }
  }
  install(Puente, 'fh', skill => 'texto de ' + skill.id, {
    claude: async () => { consultas++; return [{name: 'uno', status: {status: 'connected'}}]; },
    codex: () => new Promise((_, rechazar) => { soltar = () => rechazar(Error('PRIVADO')); }),
  }, Promise.resolve(['claude', 'codex']));
  const puente = new Puente();
  const server = createServer((req, res) => puente.handle(req, res)).listen(0, '127.0.0.1');
  t.after(() => server.close());
  await once(server, 'listening');
  const base = 'http://127.0.0.1:' + server.address().port;
  const lista = async () => (await (await fetch(base + '/api/mcp', {headers: {clave: '1'}})).json()).data.map(s => s.name);

  const ajeno = await fetch(base + '/api/mcp');
  assert.equal(ajeno.status, 401);
  assert.doesNotMatch(await ajeno.text(), /Claude/);
  assert.equal(consultas, 0, 'Sin permiso no se lanza ningún CLI');
  const primeras = await Promise.all([lista(), lista(), lista()]);
  assert.equal(primeras[0].at(-1), 'Codex · comprobando');
  assert.equal(consultas, 1);
  soltar();
  await new Promise(setImmediate);
  assert.deepEqual(await lista(), ['Claude · uno', 'Codex · sin respuesta · falló']);
  assert.equal(consultas, 1);
  assert.deepEqual(avisos.map(a => a.type), ['mcp.status.changed', 'mcp.status.changed']);

  const nombre = encodeURIComponent('Codex · sin respuesta · falló');
  const rechazada = await fetch(base + '/api/experimental/mcp/' + nombre + '/connect', {method: 'POST'});
  assert.equal(rechazada.status, 401);
  assert.equal(avisos.length, 2);
  const accion = await fetch(base + '/api/experimental/mcp/' + nombre + '/connect', {method: 'POST', headers: {clave: '1'}});
  assert.equal(accion.status, 204);
  assert.equal(avisos.at(-1).data.message, 'No se pudo consultar Codex.');
  assert.doesNotMatch(JSON.stringify(avisos), /PRIVADO/);
});

test('une las skills iguales y conserva la versión de cada CLI si difieren', t => {
  const home = carpeta(t);
  const skill = (ruta, texto) => { mkdirSync(join(home, ruta), {recursive: true}); writeFileSync(join(home, ruta, 'SKILL.md'), texto); };
  skill('.claude/skills/comun', '---\nname: comun\ndescription: >\n  Dos\n  líneas\n---\nCuerpo');
  skill('.agents/skills/comun', '---\nname: comun\ndescription: >\n  Dos\n  líneas\n---\nCuerpo');
  skill('.claude/skills/otra', '---\ndescription: "A"\n---\nde Claude');
  skill('.codex/skills/otra', '---\ndescription: B\n---\nde Codex');
  skill('.codex/skills/.system', 'interna');
  const filas = skills('/no-existe', ['claude', 'codex'], home, {});
  assert.deepEqual(filas.map(f => [f.id, f.name, f.description, f.content]), [
    ['otra', 'Claude · otra', 'A', 'de Claude'],
    ['comun', 'Claude y Codex · comun', 'Dos líneas', 'Cuerpo'],
    ['otra-codex', 'Codex · otra-codex', 'B', 'de Codex'],
  ].sort((a, b) => a[1].localeCompare(b[1])));
  // Una skill personal puede ser un enlace. La de un repositorio no sale de él.
  symlinkSync(join(home, '.claude/skills/otra'), join(home, '.claude/skills/enlace'));
  const repo = carpeta(t);
  mkdirSync(join(repo, '.claude/skills/robo'), {recursive: true});
  mkdirSync(join(repo, '.claude/skills/propia'));
  writeFileSync(join(repo, '.claude/skills/propia/SKILL.md'), 'ok');
  symlinkSync(join(home, '.claude/skills/otra/SKILL.md'), join(repo, '.claude/skills/robo/SKILL.md'));
  symlinkSync(repo, join(home, 'atajo'));
  for (const ruta of [repo, repo + '/', repo + '/.claude/..', join(home, 'atajo')]) {
    assert.deepEqual(skills(ruta, ['claude'], home, {}).map(f => f.id), ['comun', 'enlace', 'otra', 'propia'], ruta);
  }
  // Una carpeta que contiene al home no vuelve ajenas las skills personales.
  assert.deepEqual(skills(join(home, '..'), ['claude'], home, {}).map(f => f.id), ['comun', 'enlace', 'otra']);
  assert.deepEqual(skills(home + '/', ['claude'], home, {}).map(f => f.id), ['comun', 'enlace', 'otra']);
  assert.deepEqual(skills('/no-existe', ['codex'], home, {}).map(f => f.name), ['Codex · comun', 'Codex · otra']);
});

function ventanas(t) {
  const dir = join(carpeta(t), 'ventanas');
  const previas = process.listeners('exit');
  const nuevas = () => process.listeners('exit').filter(f => !previas.includes(f));
  t.after(() => nuevas().forEach(f => process.off('exit', f)));
  class Puente {
    deletedSessions = new Set();
    avisos = [];
    registros = new Map();
    lista = [];
    state = {
      all: () => [...this.registros.values()], get: id => this.registros.get(id), partsOf: () => [],
      createSession: id => {
        if (!this.registros.has(id)) this.registros.set(id, {session: {id}, messages: []});
        return this.registros.get(id);
      },
    };
    listen() {}
    appendNotice(_, texto) { this.avisos.push(texto); }
    backendName() {} defaultModel() {}
    async handle(req, res) {
      res.writeHead(200);
      const limite = Number(new URL(req.url, 'http://x').searchParams.get('limit')) || undefined;
      res.end(JSON.stringify(/^\/api\/session(\?|$)/.test(req.url) ? {data: this.lista.slice(0, limite)} : {hecho: true}));
    }
  }
  let viva = true;
  keepChats(Puente, m => ({id: m.id, type: m.role, text: m.text}), dir, () => viva);
  return {
    dir,
    abrir() {
      const puente = new Puente();
      const antes = nuevas();
      puente.listen();
      const salida = nuevas().find(f => !antes.includes(f));
      return Object.assign(puente, {
        cerrar() { process.off('exit', salida); salida(); },
        async pedir(method, url) {
          const res = {writeHead(estado) { this.statusCode = estado; }, end(cuerpo) { this.cuerpo = JSON.parse(cuerpo); }};
          await puente.handle({method, url}, res);
          return res;
        },
        async escribir(id, ...textos) {
          const res = await puente.pedir('POST', '/api/session/' + id + '/prompt');
          if (res.statusCode === 200) textos.forEach((text, i) =>
            puente.state.get(id).messages.push({id: text, role: i % 2 ? 'assistant' : 'user', text}));
          return res;
        },
      });
    },
    morir() { viva = false; },
  };
}
const textos = registro => registro.history?.map(m => m.text);

test('al volver a abrir se ven los chats usados, sin la respuesta parcial', async t => {
  const v = ventanas(t);
  const uno = v.abrir();
  const chat = uno.state.createSession('ses_a');
  uno.state.createSession('ses_vacia').messages.push({id: 'b', role: 'assistant', text: 'bienvenida'});
  await uno.escribir('ses_a', 'hola', 'listo', 'otra', 'parc');
  assert.equal((await uno.pedir('POST', '/api/session/..%2Ffuera/prompt')).statusCode, 200);
  chat.busy = true;
  uno.cerrar();
  assert.deepEqual(readdirSync(v.dir), ['ses_a.json']);
  assert.equal(statSync(join(v.dir, 'ses_a.json')).mode & 0o777, 0o600);

  const dos = v.abrir();
  const vuelto = dos.state.createSession('ses_a');
  assert.deepEqual(textos(vuelto), ['hola', 'listo']);
  dos.appendNotice(vuelto, 'Resumed without showing history: x');
  dos.appendNotice(vuelto, 'Cannot restore: x');
  assert.deepEqual(dos.avisos, ['Cannot restore: x']);
  // Las aperturas vacías más recientes no desplazan al chat.
  dos.lista = [{id: 'ses_v1'}, {id: 'ses_v2'}, {id: 'ses_hija', parentID: 'ses_a'}, {id: 'ses_a'}, {id: 'ses_v3'}];
  assert.deepEqual((await dos.pedir('GET', '/api/session?limit=2')).cuerpo.data.map(s => s.id), ['ses_hija', 'ses_a']);
  await assert.rejects(dos.pedir('GET', '//'), 'Una dirección inválida no puede cerrar la ventana');

  await dos.escribir('ses_a', 'sigue');
  dos.state.createSession('ses_a');
  dos.cerrar();
  const tres = v.abrir();
  assert.deepEqual(textos(tres.state.createSession('ses_a')), ['hola', 'listo', 'sigue']);
  await tres.pedir('DELETE', '/api/session/ses_a');
  tres.deletedSessions.add('ses_a');
  tres.cerrar();
  assert.deepEqual(readdirSync(v.dir), []);
});

test('dos ventanas no pisan ni reviven el mismo chat', async t => {
  const v = ventanas(t);
  const primera = v.abrir();
  primera.state.createSession('ses_a');
  await primera.escribir('ses_a', 'hola', 'listo');
  primera.cerrar();

  const a = v.abrir(), b = v.abrir();
  a.state.createSession('ses_a'); b.state.createSession('ses_a');
  await a.escribir('ses_a', 'desde A');
  const ocupada = await b.escribir('ses_a', 'desde B');
  assert.equal(ocupada.statusCode, 400);
  assert.match(ocupada.cuerpo.message, /otra ventana/);
  assert.equal((await b.pedir('DELETE', '/api/session/ses_a')).statusCode, 400);
  a.cerrar();
  // B conserva una copia vieja: escribir desde ella perdería el turno de A.
  assert.match((await b.escribir('ses_a', 'desde B')).cuerpo.message, /cambió/);
  b.cerrar();
  const c = v.abrir();
  assert.deepEqual(textos(c.state.createSession('ses_a')), ['hola', 'listo', 'desde A']);
  await c.pedir('DELETE', '/api/session/ses_a');

  // Si la ventana dueña murió sin limpiar, otra puede continuar.
  v.morir();
  const d = v.abrir();
  d.state.createSession('ses_a');
  assert.equal((await d.escribir('ses_a', 'sigo')).statusCode, 200);
});
