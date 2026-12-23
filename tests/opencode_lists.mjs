// node --test tests/opencode_lists.mjs
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { claudeServers, codexServers, install } from '../adapters/opencode/lists.mjs';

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
  install(Puente, 'fh', {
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
