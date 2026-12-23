// La ventana del PC y el móvil acceden al mismo puente, limitado a la carpeta elegida.
import { AsyncLocalStorage } from 'node:async_hooks';
import { execFileSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { existsSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { createServer, request } from 'node:http';
import { homedir, networkInterfaces } from 'node:os';
import { basename, join } from 'node:path';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
import { openDevice } from './device.mjs';
import { enableService, disableService } from './service.mjs';
import { install } from './lists.mjs';
import { historyStore } from './history.mjs';
import { createMobile } from './mobile.mjs';
import { authorized, discoverProjects, projectIdentity } from './projects.mjs';

const [action, fh, initial] = process.argv.slice(2);
const directory = realpathSync('.');
const base = import.meta.dirname;
const modules = join(base, 'node_modules');
const binary = join(modules, '@opencode/cli-linux-x64/bin/opencode');
const projectsRoot = join(homedir(), 'Projects');
const unit = path => 'fh-opencode-' + createHash('sha256').update(JSON.stringify([path, process.env.FH_HOME])).digest('hex').slice(0, 20);
const name = unit(directory);
const state = join(homedir(), '.local/state/foreman-opencode', name);
const runtimeBase = process.env.XDG_RUNTIME_DIR || '/run/user/' + process.getuid();
const runtime = join(runtimeBase, name);
const control = join(runtime, 'control.sock');
const endpoint = server => 'http://' + server.address().address + ':' + server.address().port;

function isTailnet(ip) {
  return /^100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\./.test(ip);
}

function address() {
  const ip = networkInterfaces().tailscale0?.find(entry => entry.family === 'IPv4')?.address;
  if (!isTailnet(ip)) throw Error('Conecta Tailscale en el PC.');
  return ip;
}

async function listen(server, ...args) {
  server.listen(...args);
  await once(server, 'listening');
}

function local(path, socketPath = control) {
  return new Promise((resolve, reject) => {
    const req = request({socketPath, path, method: 'POST', agent: false}, res => {
      let body = '';
      res.on('data', chunk => { body += chunk; });
      res.on('end', () => {
        try { resolve(JSON.parse(body)); } catch { reject(Error('Servidor no disponible.')); }
      });
      res.on('error', reject);
    });
    req.once('error', reject).setTimeout(3000, () => req.destroy()).end();
  });
}

async function serve() {
  const info = statSync(runtime);
  if (info.uid !== process.getuid() || info.mode & 0o077) throw Error('El directorio de sesión debe ser privado.');
  process.umask(0o077);
  process.env.OPENCODE_ACP_CLIENT_STATE = runtime;
  process.env.OPENCODE_ACP_CLIENT_SESSION_MAP = join(runtime, 'sessions.json');
  process.env.OPENCODE_ACP_CLIENT_TRACE = '0';
  const device = openDevice(state);
  const { projectMessage } = await import('./node_modules/opencode-acp-client/dist/project.js');
  const { formatSkillBlock } = await import('./node_modules/opencode-acp-client/dist/skills.js');
  const { BridgeServer, projectIdFor, sessionListQuery } = await import('./node_modules/opencode-acp-client/dist/server.js');
  const projects = directory === projectsRoot ? {root: directory, directories: discoverProjects(directory)} : undefined;
  const first = projects ? projects.directories[0] : directory;
  if (!first) throw Error('No se encontraron proyectos para compartir.');
  const identities = new Map((projects?.directories ?? [first]).map(dir => [dir, projectIdentity(dir)]));
  if (projects) projects.identities = identities;
  const allowed = dir => projects ? authorized(projects, dir)
    : dir === first && identities.get(dir) === projectIdentity(dir);
  // No usar listen() del puente: su HTTP normal permite shell, PTY y archivos.
  // El puente usa this.location en las respuestas y en los eventos de creación.
  // Aislar el valor por petición permite dos ventanas concurrentes en A y B.
  const context = new AsyncLocalStorage();
  class SharedBridge extends BridgeServer {
    get location() { return context.getStore() ?? super.location; }
  }
  install(SharedBridge, fh, formatSkillBlock);
  const bridge = new SharedBridge({command: fh, args:['acp', '--terminal', '--models-only'],
    directory: first, clientVersion: JSON.parse(readFileSync(join(modules, '@opencode/cli-linux-x64/package.json'))).version,
    onLog: () => {}});
  if (projects) {
    // El puente crea el primer chat con la ubicación del servidor. Fijarla antes
    // de que una consulta de otra carpeta elija el directorio de ejecución.
    bridge.ensureSession(first);
  }
  const save = historyStore(state, bridge, allowed, identities, projectIdFor, projectMessage);
  const checkpoint = setInterval(save, 2000);
  checkpoint.unref();
  const upstream = {socketPath: join(runtime, 'chat.sock')};
  const chat = createServer((req, res) => {
    const url = new URL(req.url, 'http://localhost');
    const filter = url.searchParams.get('location[directory]');
    const dir = filter ?? first;
    if ((!projects || filter) && !allowed(dir)) return res.writeHead(403).end();
    const location = {directory: dir, project: {id: projectIdFor(dir), directory: dir, canonical: dir}};
    if (projects && req.method === 'GET' && ['/api/session', '/api/project'].includes(url.pathname)) {
      // Nunca listar los borradores de arranque, alias del mapa de reanudación
      // ni proyectos que hayan salido del conjunto autorizado.
      const active = projects.directories.filter(path => authorized(projects, path));
      res.setHeader('content-type', 'application/json');
      if (url.pathname === '/api/project') {
        const visible = url.searchParams.get('archived') === 'true' ? [] : active;
        return res.end(JSON.stringify(visible.map(canonical => ({
          id: projectIdFor(canonical), canonical, sandboxes: [], time: {created:0, updated:0, active:0},
        }))));
      }
      const rows = bridge.state.all()
        .filter(r => !r.precreated || r.messages.some(m => m.role === 'user'))
        .map(r => r.session)
        .filter(s => active.includes(s.location.directory) && (!filter || s.location.directory === filter));
      return res.end(JSON.stringify({data: sessionListQuery(rows, url.searchParams), cursor: {}}));
    }
    // OpenCode consulta los comandos antes de crear un chat. El puente solo los
    // descubre si existe una sesión en la carpeta. Reutiliza este borrador al crearla.
    if (projects && url.pathname === '/api/command' && !bridge.state.all().some(r => r.directory === dir)) {
      const draft = bridge.state.createSession(location, basename(dir));
      draft.directory = dir;
      draft.precreated = true;
    }
    context.run(location, () => bridge.handle(req, res)).catch(() => {
      if (!res.headersSent) res.writeHead(502);
      res.end();
    });
  });
  await listen(chat, upstream.socketPath);
  const access = {
    upstream, directory: first, projects, projectId: projectIdFor,
    permissionSession: id => bridge.pendingPermissions.get(id)?.sessionId,
    sessionDirectory(id) {
      const record = bridge.state.get(id);
      return record?.directory ?? record?.session.location.directory;
    },
  };
  const phone = createMobile({...access, device, onStatus(stage, status) {
    if (status >= 400 || stage === 'pair') console.error('mobile', stage, status);
  }});
  phone.server.prependListener('connection', socket => {
    if (!isTailnet(socket.remoteAddress)) socket.destroy();
  });
  // El cliente local puede omitir la carpeta. Cada ventana debe conservar su
  // proyecto incluso cuando otra esté abierta en un directorio diferente.
  const desktops = new Map();
  async function desktop(dir) {
    const token = randomBytes(32).toString('base64url');
    const { server } = createMobile({...access, directory: dir, desktopToken: token});
    await listen(server, 0, '127.0.0.1');
    return {server, token};
  }
  await listen(phone.server, device.port, address());
  bridge.listenUrl = endpoint(phone.server);
  // Solo el propietario puede pedir otro código o reconectar la terminal local.
  const commands = createServer((req, res) => {
    if (req.method !== 'POST') return res.writeHead(405).end();
    if (req.url === '/desktop' || (projects && req.url.startsWith('/desktop?'))) {
      const dir = new URL(req.url, 'http://localhost').searchParams.get('directory') ?? first;
      if (projects && !authorized(projects, dir)) return res.end('{}');
      if (!desktops.has(dir)) desktops.set(dir, desktop(dir));
      return desktops.get(dir).then(({server, token}) => {
        res.end(JSON.stringify({client: endpoint(server), token}));
      }).catch(() => {
        desktops.delete(dir);
        res.writeHead(503).end();
      });
    }
    if (req.url === '/pair') return res.end(JSON.stringify({url: bridge.listenUrl + '/auth/connect/' + phone.pair()}));
    res.writeHead(404).end();
  });
  await listen(commands, control);
  process.once('SIGTERM', async () => {
    clearInterval(checkpoint);
    save();
    const clients = await Promise.allSettled(desktops.values());
    const localServers = clients.filter(c => c.status === 'fulfilled').map(c => c.value.server);
    for (const server of [commands, phone.server, ...localServers, chat]) {
      server.close();
      server.closeAllConnections();
    }
    await bridge.close();
    process.exit(0);
  });
}

function execute(file, args) {
  process.execve(file, [file, ...args], process.env);
}

async function main() {
  process.env.XDG_CONFIG_HOME = join(base, 'config');
  for (const key of Object.keys(process.env)) if (key.startsWith('OPENCODE_')) delete process.env[key];
  // Un CLI abierto desde una ventana hereda su cliente inicial.
  delete process.env.FH_ACP_CLIENT;
  process.env.OPENCODE_BIN = binary;
  if (action === 'serve') return serve();
  if (action === 'open') {
    const common = join(runtimeBase, unit(projectsRoot), 'control.sock');
    const shared = !existsSync(control) && directory.startsWith(projectsRoot + '/') && existsSync(common)
      ? await local('/desktop?' + new URLSearchParams({directory}), common) : {};
    if (!shared.client && (!existsSync(control) || directory === projectsRoot)) {
      return execute(process.execPath, [join(base, 'standalone.mjs'),
        '--standalone', '--', fh, 'acp', '--terminal', initial, '--models-only']);
    }
    const {client, token} = shared.client ? shared : await local('/desktop');
    process.env.OPENCODE_PASSWORD = token;
    process.env.OPENCODE_SERVER_PASSWORD = token;
    return execute(binary, ['--server', client, directory]);
  }
  if (action === '--stop') {
    // La revocación se puede repetir aun si la unidad ya no existe.
    try { disableService(state, name); }
    finally { openDevice(state).revoke(); }
    return;
  }
  if (action !== 'pair' || !process.stdout.isTTY) throw Error('Usa fh pair o fh pair --stop en una terminal.');
  if (directory === '/' || directory === realpathSync(homedir())) throw Error('Abre la carpeta de un proyecto antes de emparejar.');
  address();
  try { execFileSync('qrencode', ['--version'], {stdio: 'ignore'}); }
  catch { throw Error('Instala qrencode para mostrar el código.'); }
  if (!existsSync(control)) {
    openDevice(state);
    enableService(state, name, directory, [process.execPath, import.meta.filename, 'serve', fh]);
    for (let i = 0; i < 100 && !existsSync(control); ++i) await delay(100);
  }
  const { url } = await local('/pair');
  const link = new URL(url);
  const qr = JSON.stringify({code: link.pathname.split('/').pop(), urls: [link.origin]});
  console.log('Foreman OpenCode · ' + directory);
  console.log(directory === projectsRoot
    ? 'El teléfono podrá leer y controlar los chats compartidos de todos los proyectos detectados.'
    : 'El teléfono podrá leer y controlar los chats compartidos de esta carpeta.');
  console.log('Activa Tailscale en el iPhone y elige Scan code. Vence en cinco minutos.');
  execFileSync('qrencode', ['-t', 'UTF8', '-m', '2'], { input: qr, stdio: ['pipe', 'inherit', 'inherit'] });
  console.log('Para desconectar el proyecto ejecuta fh pair --stop en esta carpeta.');
}
main().catch(error => {
  console.error(error.message);
  process.exit(1);
});
