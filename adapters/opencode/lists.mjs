// Las listas de OpenCode muestran lo que usa cada CLI, no la configuración de OpenCode.
import { execFile, spawn } from 'node:child_process';
import { readdirSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, sep } from 'node:path';
import { createInterface } from 'node:readline';

const FRESH = 60_000;
const LIMIT = 40_000;
const label = {claude: 'Claude', codex: 'Codex'};
const message = text => String(text).replace(/\s+/g, ' ').trim().slice(0, 300);

// OpenCode abre un aviso por cada servidor «failed» o «needs_auth» en cada ventana.
// Aquí el problema va junto al nombre y su detalle aparece al elegirlo.
const problem = (name, reason, error) => ({name, reason, error, status: {status: 'disabled'}});
const signIn = name => problem(name, 'sin sesión');

// Claude solo ofrece este estado como texto: «nombre: destino - ✔ Connected».
export function claudeServers(output) {
  return output.split('\n').flatMap(line => {
    const [, name, mark, detail] = /^(\S.*?): .* - ([✔✓!✘✗⏸-]) (\S.*)$/.exec(line) ?? [];
    if (!name) return [];
    if (/needs authentication/i.test(detail)) return [signIn(name)];
    if ('✔✓'.includes(mark)) return [{name, status: {status: 'connected'}}];
    if (mark === '⏸') return [{name, status: {status: 'disabled'}}];
    if (/not trusted/i.test(detail)) return [problem(name, 'carpeta sin confianza', 'Abre claude en esta carpeta y acepta confiar en ella.')];
    return [problem(name, 'falló', message(detail))];
  });
}

export function codexServers(rows) {
  return rows.map(({name, authStatus, toolsError, serverInfo}) =>
    authStatus === 'notLoggedIn' ? signIn(name)
      : toolsError ? problem(name, 'falló', message(toolsError))
      : {name, status: {status: serverInfo ? 'connected' : 'disabled'}});
}

// Cada consulta levanta los MCP del CLI. Su grupo termina con ella o con la ventana.
const running = new Set();
const stop = pid => { try { process.kill(-pid, 'SIGTERM'); } catch { /* ya terminó */ } };
process.once('exit', () => running.forEach(stop));

// `read` recibe cada línea y las funciones para responder, terminar o fallar.
function ask(command, args, cwd, read) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, {cwd, detached: true, stdio: ['pipe', 'pipe', 'ignore']});
    if (child.pid) running.add(child.pid);
    const finish = done => value => {
      clearTimeout(timer);
      if (running.delete(child.pid)) stop(child.pid);
      done(value);
    };
    const done = finish(resolve), fail = finish(reject);
    const timer = setTimeout(() => fail(Error('Tiempo agotado')), LIMIT);
    child.once('error', fail);
    child.stdin.on('error', () => {});
    const send = value => child.stdin.write(JSON.stringify(value) + '\n');
    const lines = createInterface({input: child.stdout});
    lines.on('line', line => { try { read.line(line, {send, done, fail}); } catch (error) { fail(error); } });
    lines.once('close', () => read.end ? done(read.end()) : fail(Error('Terminó sin responder')));
    if (read.start) read.start(send); else child.stdin.end();
  });
}

function claude(cwd) {
  const output = [];
  return ask('claude', ['mcp', 'list'], cwd, {
    line: line => output.push(line),
    end: () => claudeServers(output.join('\n')),
  });
}

function codex(cwd) {
  const rows = [];
  return ask('codex', ['app-server'], cwd, {
    start: send => send({id: 1, method: 'initialize', params: {clientInfo: {name: 'foreman', version: '1'}}}),
    line(line, {send, done, fail}) {
      if (!line.startsWith('{')) return;
      const reply = JSON.parse(line);
      if (reply.method || ![1, 2].includes(reply.id)) return;
      if (reply.error) return fail(Error('Codex rechazó la consulta'));
      const page = cursor => send({id: 2, method: 'mcpServerStatus/list', params: {detail: 'toolsAndAuthOnly', cursor}});
      if (reply.id === 1) { send({method: 'initialized'}); return page(null); }
      rows.push(...reply.result.data);
      if (reply.result.nextCursor) page(reply.result.nextCursor);
      else done(codexServers(rows));
    },
  });
}

// Solo valores de una línea o bloques con > y |, que son los que usan las skills.
function front(raw, key) {
  const [, head = ''] = /^---\r?\n([\s\S]*?)\r?\n---/.exec(raw) ?? [];
  const [, value = '', block = ''] = new RegExp('^' + key + ':[ \\t]*(.*)((?:\\r?\\n[ \\t]+.*)*)', 'm').exec(head) ?? [];
  const text = /^[>|][+-]?$/.test(value.trim()) ? block : value + block;
  return text.replace(/\s+/g, ' ').trim().replace(/^(["'])(.*)\1$/, '$2');
}

// Las skills propias de cada CLI y las de la carpeta. No incluye las de sus plugins.
export function skills(directory, active, home = homedir(), env = process.env) {
  // La primera carpeta de cada CLI es la del repositorio. Las demás son personales.
  let repo;
  try { repo = realpathSync(directory); } catch { /* solo quedan las personales */ }
  const personal = repo === realpathSync(home);
  const roots = {
    claude: [join(directory, '.claude/skills'), join(env.CLAUDE_CONFIG_DIR ?? join(home, '.claude'), 'skills')],
    codex: [join(directory, '.agents/skills'), join(env.CODEX_HOME ?? join(home, '.codex'), 'skills'), join(home, '.agents/skills')],
  };
  const found = new Map();
  for (const client of active) {
    const seen = new Set();
    for (const [index, root] of roots[client].entries()) {
      const local = index === 0 && !personal;
      let names = [];
      try { names = readdirSync(root); } catch { continue; }
      for (const id of names) {
        if (id.startsWith('.') || seen.has(id)) continue;
        const path = join(root, id, 'SKILL.md');
        let raw;
        try {
          // Las skills personales suelen ser enlaces. Las de un repositorio no
          // pueden apuntar a archivos de fuera.
          const real = realpathSync(path);
          if (local && !real.startsWith(join(repo, sep))) continue;
          const info = statSync(real);
          if (!info.isFile() || info.size > 1 << 20) continue;
          raw = readFileSync(real, 'utf8');
        } catch { continue; }
        seen.add(id);
        // Una skill igual en ambos es una sola fila. Si difiere, cada CLI conserva la suya.
        const same = found.get(id);
        if (same?.raw === raw) { same.clients.push(client); continue; }
        const key = same ? id + '-' + client : id;
        found.set(key, {id: key, raw, path, directory: join(root, id), clients: [client]});
      }
    }
  }
  return [...found.values()].map(({id, raw, path, directory, clients}) => ({
    id, path, directory, name: clients.map(client => label[client]).join(' y ') + ' · ' + id,
    description: front(raw, 'description'),
    content: raw.replace(/^---\r?\n[\s\S]*?\r?\n---(?:\r?\n)?/, ''),
  })).sort((a, b) => a.name.localeCompare(b.name));
}

function clients(fh) {
  return new Promise(resolve => execFile(fh, ['profile'], {timeout: 5000}, (error, stdout) => {
    try { const own = JSON.parse(stdout).clients; resolve(Object.keys(label).filter(client => own.includes(client))); }
    catch { resolve(Object.keys(label)); }
  }));
}

// El puente responde esta ruta con los MCP de opencode.json, que Foreman no usa.
export function install(BridgeServer, fh, format, probes = {claude, codex}, active = clients(fh)) {
  const {handle, skillBlock} = BridgeServer.prototype;
  const folders = new Map();

  function refresh(bridge, directory, entry) {
    entry.running = true;
    const pending = entry.clients.map(async client => {
      let servers;
      try { servers = await probes[client](directory); }
      catch { servers = [problem('sin respuesta', 'falló', 'No se pudo consultar ' + label[client] + '.')]; }
      entry.lists[client] = servers.map(({name, reason, error, status}) => ({
        name: [label[client], name, ...(reason ? [reason] : [])].join(' · '), status,
        help: error ?? (reason ? 'En un chat con ' + label[client] + ' escribe /mcp login ' + name
          : 'Este servidor lo administra ' + label[client] + '. Cámbialo en su configuración.'),
      }));
      // OpenCode vuelve a pedir la lista al recibir este aviso.
      bridge.hub.emit({type: 'mcp.status.changed', location: {directory}, data: {server: label[client]}});
    });
    Promise.all(pending).finally(() => { entry.running = false; entry.time = Date.now(); });
  }

  function list(bridge, directory, active) {
    let entry = folders.get(directory);
    if (!entry) folders.set(directory, entry = {clients: active, lists: {}, time: 0, running: false});
    if (!entry.running && Date.now() - entry.time > FRESH) refresh(bridge, directory, entry);
    return entry.clients.flatMap(client => entry.lists[client]?.map(({name, status}) => ({name, status})) ??
      [{name: label[client] + ' · comprobando', status: {status: 'pending'}}]);
  }

  // La lista y el texto que recibe el modelo salen de la misma búsqueda.
  let enabled = Object.keys(label);
  active.then(value => { enabled = value; });
  BridgeServer.prototype.skillBlock = function (id, directory = this.location.directory) {
    const skill = skills(directory, enabled).find(item => item.id === id);
    return skill ? format(skill) : skillBlock.call(this, id, directory);
  };

  BridgeServer.prototype.handle = async function (req, res) {
    const url = new URL(req.url ?? '/', 'http://localhost');
    const chosen = req.method === 'POST' && /^\/api\/experimental\/mcp\/([^/]+)\/(?:dis)?connect$/.exec(url.pathname)?.[1];
    const listed = req.method === 'GET' && {
      '/api/mcp': directory => list(this, directory, enabled),
      '/api/skill': directory => skills(directory, enabled).map(({directory, ...skill}) => skill),
    }[url.pathname];
    if (!chosen && !listed) return handle.call(this, req, res);
    const directory = url.searchParams.get('location[directory]') ?? this.options.directory;
    await active;
    // El puente comprueba primero el origen y la contraseña. Sin su 200 no se consulta nada.
    const {writeHead, end} = res;
    const server = chosen && Object.values(folders.get(directory)?.lists ?? {}).flat()
      .find(item => encodeURIComponent(item.name) === chosen);
    res.writeHead = function (status, ...rest) {
      // Conectar o desconectar es del CLI. Se explica cómo, sin cambiar nada.
      return server && status === 200 ? writeHead.call(this, 204) : writeHead.call(this, status, ...rest);
    };
    res.end = (body, ...rest) => {
      if (server && res.statusCode === 204) {
        this.hub.emit({type: 'tui.toast.show', location: {directory},
          data: {title: server.name, message: server.help, variant: 'info', duration: 8000}});
        return end.call(res);
      }
      if (listed && res.statusCode === 200) {
        body = JSON.stringify({...JSON.parse(body), data: listed(directory)});
      }
      return end.call(res, body, ...rest);
    };
    return handle.call(this, req, res);
  };
}
