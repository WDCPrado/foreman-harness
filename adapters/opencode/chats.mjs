// Conserva lo que muestra cada chat al cerrar su ventana. El modelo retoma la
// conversación desde su CLI: estos mensajes nunca se le envían.
import { lstatSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { readPrivate, writePrivate } from './device.mjs';
import { visibleMessages } from './history.mjs';

const valid = id => /^ses_[\w-]+$/.test(id);
// Acciones que cambian un chat. Leerlo o responder a un permiso no lo reserva.
const change = /^\/api\/session\/([^/]+)(?:\/(?:prompt|command|shell|model|rename|move|compact|generate))?$/;

// Un proceso ajeno pudo tomar el número de una ventana que se cerró mal.
function windowAlive(pid) {
  try { return readFileSync('/proc/' + Number(pid) + '/cmdline', 'utf8').includes('standalone.mjs'); }
  catch { return false; }
}

export function keepChats(BridgeServer, projectMessage, folder, alive = windowAlive) {
  mkdirSync(folder, {recursive: true, mode: 0o700});
  const info = lstatSync(folder);
  if (!info.isDirectory() || realpathSync(folder) !== folder || info.uid !== process.getuid() || info.mode & 0o077) {
    throw Error('Se requiere una carpeta privada sin enlaces para guardar los chats.');
  }
  const path = id => join(folder, id + '.json');
  const lock = id => join(folder, id + '.lock');
  const version = id => lstatSync(path(id), {throwIfNoEntry: false})?.mtimeMs;

  const {listen, appendNotice, handle} = BridgeServer.prototype;
  BridgeServer.prototype.listen = function (...args) {
    const stamps = new Map(), seen = new Map(), own = new Set();
    const restore = record => {
      const {id} = record.session;
      if (!valid(id) || record.history || record.messages.length) return record;
      seen.set(id, version(id));
      try {
        const messages = readPrivate(path(id));
        if (Array.isArray(messages)) record.history = messages;
      } catch { console.error('No se pudo leer un chat guardado.'); }
      return record;
    };
    const create = this.state.createSession;
    this.state.createSession = (...values) => restore(create.apply(this.state, values));
    this.state.all().forEach(restore);

    // Una sola ventana escribe en cada chat. Devuelve por qué esta no puede.
    this.claim = id => {
      if (!valid(id) || own.has(id)) return;
      for (let tries = 0; ; tries++) {
        try { writeFileSync(lock(id), String(process.pid), {mode: 0o600, flag: 'wx'}); break; }
        catch (error) {
          if (error.code !== 'EEXIST' || tries) return 'No se pudo reservar este chat.';
          let owner;
          try { owner = readFileSync(lock(id), 'utf8'); } catch { continue; }
          if (alive(owner)) return 'Este chat está abierto en otra ventana. Continúa allí o ciérrala.';
          rmSync(lock(id), {force: true});
        }
      }
      if (seen.has(id) && seen.get(id) !== version(id)) {
        rmSync(lock(id), {force: true});
        return 'Este chat cambió en otra ventana. Vuelve a abrir Foreman OpenCode para continuarlo.';
      }
      own.add(id);
    };

    const save = () => {
      for (const record of this.state.all()) {
        const {id, parentID} = record.session;
        // Los subagentes se leen en su chat principal.
        if (parentID || !own.has(id) || this.deletedSessions.has(id)) continue;
        // Una respuesta en curso no se guarda: tampoco cuenta como cambio.
        const stamp = record.busy ? 'b' + record.messages.findLastIndex(m => m.role === 'user')
          : [record.messages.length, record.messages.at(-1)?.id].join();
        if (stamps.get(id) === stamp) continue;
        try {
          const messages = visibleMessages(this, record, projectMessage);
          if (messages) writePrivate(path(id), messages);
          stamps.set(id, stamp);
        } catch { console.error('No se pudo guardar un chat de OpenCode.'); }
      }
      // Eliminar un chat en OpenCode también borra lo que se veía.
      for (const id of this.deletedSessions) if (own.has(id)) rmSync(path(id), {force: true});
    };
    setInterval(save, 2000).unref();
    process.once('exit', () => {
      save();
      for (const id of own) rmSync(lock(id), {force: true});
    });
    return listen.apply(this, args);
  };

  BridgeServer.prototype.handle = async function (req, res) {
    const url = new URL(req.url ?? '/', 'http://localhost');
    const id = !['GET', 'HEAD', 'OPTIONS'].includes(req.method) && change.exec(url.pathname)?.[1];
    const refused = id && this.claim?.(id);
    if (refused) {
      // El puente comprueba primero el origen y la contraseña.
      const {writeHead, end} = res;
      req.method = 'GET';
      req.url = '/api/health';
      res.writeHead = (status, ...rest) => writeHead.call(res, status === 200 ? 400 : status, ...rest);
      res.end = (body, ...rest) => end.call(res, res.statusCode === 400
        ? JSON.stringify({_tag: 'InvalidRequestError', message: refused}) : body, ...rest);
    } else if (req.method === 'GET' && url.pathname === '/api/session') {
      // Cada ventana abre un chat vacío para leer el catálogo. No es uno que
      // retomar, así que se descarta antes de aplicar el límite pedido.
      const limit = Number.parseInt(url.searchParams.get('limit') ?? '', 10);
      url.searchParams.delete('limit');
      req.url = url.pathname + url.search;
      const {end} = res;
      res.end = (body, ...rest) => {
        if (res.statusCode === 200) {
          const reply = JSON.parse(body);
          const data = reply.data.filter(({id, parentID}) => parentID ||
            this.state.get(id)?.messages.some(m => m.role === 'user') || (valid(id) && version(id)));
          body = JSON.stringify({...reply, data: limit > 0 ? data.slice(0, limit) : data});
        }
        return end.call(res, body, ...rest);
      };
    }
    return handle.call(this, req, res);
  };

  // El conector avisa que no hay historial. Aquí sí se ve.
  BridgeServer.prototype.appendNotice = function (record, text, ...rest) {
    if (record.history?.length && String(text).startsWith('Resumed without showing history')) return;
    return appendNotice.call(this, record, text, ...rest);
  };
}
