// La ventana del PC y el móvil acceden al mismo puente, limitado a la carpeta elegida.
import { execFileSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { existsSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { createServer, request } from 'node:http';
import { homedir, networkInterfaces } from 'node:os';
import { join } from 'node:path';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
import { createMobile } from './mobile.mjs';

const [action, fh, initial] = process.argv.slice(2);
const directory = realpathSync('.');
const base = import.meta.dirname;
const modules = join(base, 'node_modules');
const binary = join(modules, '@opencode/cli-linux-x64/bin/opencode');
const name = 'fh-opencode-' + createHash('sha256').update(JSON.stringify([directory, process.env.FH_HOME])).digest('hex').slice(0, 20);
const runtime = join(process.env.XDG_RUNTIME_DIR || '/run/user/' + process.getuid(), name);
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

function local(path) {
  return new Promise((resolve, reject) => {
    const req = request({socketPath: control, path, method: 'POST', agent: false}, res => {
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
  const { BridgeServer } = await import('./node_modules/opencode-acp-client/dist/server.js');
  // No usar listen() del puente: su HTTP normal permite shell, PTY y archivos.
  const bridge = new BridgeServer({command: fh, args:['acp', '--terminal', '--models-only'],
    directory, clientVersion: JSON.parse(readFileSync(join(modules, '@opencode/cli-linux-x64/package.json'))).version,
    onLog: () => {}});
  const upstream = {socketPath: join(runtime, 'chat.sock')};
  const chat = createServer((req, res) => {
    bridge.handle(req, res).catch(() => {
      if (!res.headersSent) res.writeHead(502);
      res.end();
    });
  });
  await listen(chat, upstream.socketPath);
  const access = {upstream, directory, permissionSession: id => bridge.pendingPermissions.get(id)?.sessionId};
  const phone = createMobile(access);
  phone.server.prependListener('connection', socket => {
    if (!isTailnet(socket.remoteAddress)) socket.destroy();
  });
  const token = randomBytes(32).toString('base64url');
  const pc = createMobile({...access, desktopToken: token});
  await listen(pc.server, 0, '127.0.0.1');
  await listen(phone.server, 0, address());
  bridge.listenUrl = endpoint(phone.server);
  const client = endpoint(pc.server);
  // Solo el propietario puede pedir otro código o reconectar la terminal local.
  const commands = createServer((req, res) => {
    if (req.method !== 'POST') return res.writeHead(405).end();
    if (req.url === '/desktop') return res.end(JSON.stringify({client, token}));
    if (req.url === '/pair') return res.end(JSON.stringify({url: bridge.listenUrl + '/auth/connect/' + phone.pair()}));
    res.writeHead(404).end();
  });
  await listen(commands, control);
  process.once('SIGTERM', async () => {
    for (const server of [commands, phone.server, pc.server, chat]) {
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
  process.env.OPENCODE_BIN = binary;
  if (action === 'open' && !existsSync(control)) {
    return execute(process.execPath, [join(modules, 'opencode-acp-client/dist/index.js'),
      '--standalone', '--', fh, 'acp', '--terminal', initial, '--models-only']);
  }
  if (action === 'serve') return serve();
  if (action === 'open') {
    const {client, token} = await local('/desktop');
    process.env.OPENCODE_PASSWORD = token;
    process.env.OPENCODE_SERVER_PASSWORD = token;
    return execute(binary, ['--server', client]);
  }
  if (action === '--stop') {
    execFileSync('systemctl', ['--user', 'stop', name + '.service']);
    return;
  }
  if (action !== 'pair' || !process.stdout.isTTY) throw Error('Usa fh pair o fh pair --stop en una terminal.');
  if (directory === '/' || directory === realpathSync(homedir())) throw Error('Abre la carpeta de un proyecto antes de emparejar.');
  address();
  try { execFileSync('qrencode', ['--version'], {stdio: 'ignore'}); }
  catch { throw Error('Instala qrencode para mostrar el código.'); }
  if (!existsSync(control)) {
    execFileSync('systemd-run', ['--user', '--collect', '--quiet', '--unit=' + name,
      '--working-directory=' + directory, '--property=RuntimeDirectory=' + name, '--property=RuntimeDirectoryMode=0700',
      ...(process.env.FH_HOME ? ['--setenv=FH_HOME'] : []),
      process.execPath, import.meta.filename, 'serve', fh]);
    for (let i = 0; i < 100 && !existsSync(control); ++i) await delay(100);
  }
  const { url } = await local('/pair');
  console.log('Foreman OpenCode · ' + directory);
  console.log('El teléfono podrá leer y controlar los chats compartidos de esta carpeta.');
  console.log('Activa Tailscale en el iPhone y elige Scan code. Vence en cinco minutos.');
  execFileSync('qrencode', ['-t', 'UTF8', '-m', '2'], { input: url, stdio: ['pipe', 'inherit', 'inherit'] });
  console.log('Para desconectar el proyecto ejecuta fh pair --stop en esta carpeta.');
}
main().catch(error => {
  console.error(error.message);
  process.exit(1);
});
