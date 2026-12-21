import { createServer, request } from 'node:http';
import { randomBytes, timingSafeEqual } from 'node:crypto';

const MAX_BODY = 64 * 1024;
const secret = () => randomBytes(32).toString('base64url');
const object = (value) => value !== null && typeof value === 'object' && !Array.isArray(value);
const keys = (value, allowed) => object(value) && Object.keys(value).every((key) => allowed.includes(key));
const word = (value) => typeof value === 'string' && value.length > 0 && value.length <= 512 && !/[\x00-\x1f\x7f]/.test(value);
const equal = (a, b) => typeof a === 'string' && typeof b === 'string' &&
  Buffer.byteLength(a) === Buffer.byteLength(b) && timingSafeEqual(Buffer.from(a), Buffer.from(b));
const error = (status) => Object.assign(new Error('Solicitud rechazada'), { status });

function model(value) {
  return keys(value, ['id', 'modelID', 'providerID', 'variant']) && word(value.providerID) &&
    word(value.id ?? value.modelID) && (value.id === undefined || word(value.id)) &&
    (value.modelID === undefined || word(value.modelID)) &&
    (value.id === undefined || value.modelID === undefined || value.id === value.modelID) &&
    (value.variant === undefined || word(value.variant));
}

// Lista cerrada: una ruta nueva del upstream nunca amplía el acceso del móvil.
function route(method, path) {
  if (method === 'GET') {
    if (/^\/api\/(command|config|plugin|experimental\/(migration\/v1|flag|job)|form|integration|reference|mcp(?:\/resource)?)$/.test(path)) return 'read';
    if (/^\/api\/(info|health|event|server|location|project(?:\/current)?|agent|model(?:\/default)?|provider|session(?:\/active)?|permission\/request)$/.test(path)) return 'read';
    if (/^\/api\/session\/ses_[\w-]+(?:\/message(?:\/[\w-]+)?|\/permission(?:\/[\w-]+)?|\/form)?$/.test(path)) return 'read';
  }
  if (method === 'POST') {
    if (path === '/api/session') return 'create';
    const action = /^\/api\/session\/ses_[\w-]+\/(prompt|command|agent|model|view|abort|interrupt|permission\/[\w-]+\/reply)$/.exec(path)?.[1];
    if (action) return action.startsWith('permission/') ? 'permission' : action;
  }
  throw error(403);
}

function validBody(action, body, directory) {
  if (!object(body)) return false;
  if (action === 'create') {
    return keys(body, ['id', 'title', 'location', 'model', 'agent']) &&
      (body.id === undefined || (typeof body.id === 'string' && /^ses_[\w-]+$/.test(body.id))) &&
      (body.title === undefined || typeof body.title === 'string') &&
      (body.agent === undefined || word(body.agent)) &&
      (body.location === undefined || (keys(body.location, ['directory']) && body.location.directory === directory)) &&
      (body.model === undefined || model(body.model));
  }
  if (action === 'command') {
    if (!word(body.name)) return false;
    const { name, ...data } = body;
    return validBody('prompt', { text: '', ...data }, directory);
  }
  if (action === 'prompt') {
    return keys(body, ['text', 'parts', 'files', 'agents', 'skills', 'id', 'messageID', 'model', 'delivery', 'resume']) &&
      (typeof body.text === 'string' || (Array.isArray(body.parts) && body.parts.length > 0)) &&
      (body.text === undefined || typeof body.text === 'string') &&
      (body.parts === undefined || (Array.isArray(body.parts) && body.parts.every((part) =>
        keys(part, ['type', 'text']) && part.type === 'text' && typeof part.text === 'string'))) &&
      ['files', 'agents', 'skills'].every((key) => body[key] === undefined || (Array.isArray(body[key]) && body[key].length === 0)) &&
      ['id', 'messageID'].every((key) => body[key] === undefined || (typeof body[key] === 'string' && /^msg_[\w-]+$/.test(body[key]))) &&
      (body.model === undefined || model(body.model)) &&
      (body.delivery === undefined || ['queue', 'steer'].includes(body.delivery)) &&
      (body.resume === undefined || typeof body.resume === 'boolean');
  }
  if (action === 'agent') return keys(body, ['agent']) && word(body.agent);
  if (action === 'model') return keys(body, ['model']) && model(body.model);
  if (action === 'view') return keys(body, ['idle']) && Number.isFinite(body.idle) && body.idle >= 0;
  if (action === 'permission') {
    const choices = ['decision', 'reply', 'response', 'outcome', 'optionId'].filter((key) => body[key] !== undefined);
    return keys(body, ['decision', 'reply', 'response', 'outcome', 'optionId', 'message']) && choices.length === 1 &&
      (choices[0] === 'optionId' ? word(body.optionId) : ['once', 'always', 'reject'].includes(body[choices[0]])) &&
      (body.message === undefined || typeof body.message === 'string');
  }
  return keys(body, []); // abort / interrupt
}

function readBody(req) {
  if (Number(req.headers['content-length']) > MAX_BODY) throw error(413);
  if (req.headers['content-encoding'] !== undefined) throw error(415);
  return new Promise((resolve, reject) => {
    let size = 0;
    const chunks = [];
    const finish = (failure, value) => {
      clearTimeout(timer);
      req.off('data', data);
      req.off('end', end);
      req.off('aborted', aborted);
      req.off('error', aborted);
      if (failure) reject(failure);
      else resolve(value);
    };
    const aborted = () => finish(error(400));
    const data = (chunk) => {
      size += chunk.length;
      if (size > MAX_BODY) finish(error(413));
      else chunks.push(chunk);
    };
    const end = () => {
      try {
        if (size && !/^application\/json(?:\s*;\s*charset=utf-8)?$/i.test(req.headers['content-type'] ?? '')) throw error(415);
        finish(null, size ? JSON.parse(Buffer.concat(chunks).toString('utf8')) : {});
      } catch (failure) { finish(failure.status ? failure : error(400)); }
    };
    const timer = setTimeout(() => finish(error(408)), 15_000);
    timer.unref();
    req.on('data', data).on('end', end).on('aborted', aborted).on('error', aborted);
  });
}

export function createMobile({ upstream, directory, now = Date.now, desktopToken, permissionSession }) {
  if (!word(directory) || !directory.startsWith('/')) throw new Error('Se requiere una carpeta absoluta');
  let target;
  if (upstream && typeof upstream === 'object' && word(upstream.socketPath)) {
    target = { socketPath: upstream.socketPath };
  } else {
    const url = new URL(upstream);
    if (url.protocol !== 'http:' || url.username || url.password || url.pathname !== '/' || url.search || url.hash) {
      throw new Error('Upstream HTTP inválido');
    }
    target = { hostname: url.hostname, port: url.port || 80 };
  }
  let pairing;
  let token = desktopToken;
  const streams = new Set();

  function answer(res, status, body) {
    res.writeHead(status, {
      'content-type': 'application/json; charset=utf-8',
      'cache-control': 'no-store',
      'referrer-policy': 'no-referrer',
      'x-content-type-options': 'nosniff',
    });
    res.end(JSON.stringify(body));
  }

  function proxy(req, res, path, body) {
    // No se copian Authorization, cookies, Origin, Host ni cabeceras de proxy.
    const headers = { accept: path.startsWith('/api/event?') ? 'text/event-stream' : 'application/json' };
    if (body !== undefined) {
      headers['content-type'] = 'application/json';
      headers['content-length'] = Buffer.byteLength(body);
    }
    if (req.headers['last-event-id'] && req.headers['last-event-id'].length <= 512) headers['last-event-id'] = req.headers['last-event-id'];
    let incoming;
    const outgoing = request({ ...target, path, method: req.method, headers, agent: false });
    const stop = () => { outgoing.destroy(); incoming?.destroy(); res.destroy(); };
    if (path.startsWith('/api/event?')) streams.add(stop);
    res.once('close', () => { streams.delete(stop); outgoing.destroy(); incoming?.destroy(); });
    const failed = () => {
      if (res.destroyed) return;
      if (res.headersSent) res.destroy();
      else answer(res, 502, { error: 'El chat no está disponible' });
    };
    outgoing.once('error', failed);
    outgoing.once('upgrade', (_response, socket) => { socket.destroy(); failed(); });
    outgoing.setTimeout(30_000, () => outgoing.destroy());
    outgoing.once('response', (response) => {
      incoming = response;
      const sse = path.startsWith('/api/event?') && response.statusCode === 200;
      if (sse) outgoing.setTimeout(0);
      // Solo el tipo de contenido cruza de vuelta; nunca cookies ni credenciales.
      res.writeHead(response.statusCode, {
        'content-type': sse ? 'text/event-stream' : 'application/json; charset=utf-8',
        'cache-control': 'no-store',
        'x-content-type-options': 'nosniff',
      });
      res.flushHeaders();
      response.once('error', failed);
      response.pipe(res);
    });
    outgoing.end(body);
  }

  const server = createServer(async (req, res) => {
    try {
      const raw = req.url ?? '';
      if (raw.length > 8192 || !raw.startsWith('/') || raw.includes('#') || /[\\\x00-\x20\x7f]/.test(raw)) throw error(400);
      const [path, query = ''] = raw.split('?');
      if (path.includes('%') || raw.split('?').length > 2 || /%(?![a-f\d]{2})/i.test(query)) throw error(400);
      if (req.headers.origin || Object.keys(req.headers).some((key) => key.startsWith('sec-fetch-')) || req.headers.upgrade) throw error(403);
      const params = new URLSearchParams(query);
      const connect = /^\/auth\/connect\/([\w-]+)$/.exec(path);
      if (connect) {
        if (desktopToken) throw error(403);
        if (req.method !== 'GET' || query || req.headers['transfer-encoding'] || Number(req.headers['content-length'] ?? 0) !== 0) throw error(403);
        const json = (req.headers.accept ?? '').split(',').some((part) => {
          const [mime, ...options] = part.trim().toLowerCase().split(';');
          return mime.trim() === 'application/json' && !options.some((option) => /^\s*q\s*=\s*0(?:\.0*)?\s*$/.test(option));
        });
        if (!json) { answer(res, 200, { message: 'Abre este enlace desde OpenCode para conectar el teléfono.' }); return; }
        if (!pairing || !equal(connect[1], pairing.code) || now() - pairing.time >= 300_000 || now() < pairing.time) throw error(403);
        pairing = undefined; // Se consume antes de cualquier operación asíncrona.
        token = secret();
        for (const stop of streams) stop();
        streams.clear();
        answer(res, 200, { token });
        return;
      }
      const credential = /^Basic ([A-Za-z\d+/]+={0,2})$/i.exec(req.headers.authorization ?? '')?.[1];
      if (!token || !equal(credential, Buffer.from(`opencode:${token}`).toString('base64')) ||
        req.rawHeaders.filter((_header, index) => index % 2 === 0 && req.rawHeaders[index].toLowerCase() === 'authorization').length !== 1) throw error(401);
      const authorizedToken = token;
      const action = route(req.method, path);
      const seen = new Set();
      for (const [key, value] of params) {
        if (seen.has(key) || /[\x00-\x1f\x7f]/.test(value)) throw error(403);
        seen.add(key);
        if (key === 'location[directory]' || key === 'directory') {
          if (value !== directory) throw error(403);
        } else {
          const allowed = action === 'read' && (path === '/api/session' ? ['limit', 'search', 'parentID', 'archived', 'cursor'] :
            /\/message$/.test(path) ? ['limit', 'before', 'after', 'cursor', 'type'] : path === '/api/model' ? ['types'] : []);
          if (!allowed || !allowed.includes(key)) throw error(403);
        }
      }
      params.set('location[directory]', directory);
      let body;
      if (action === 'read') {
        if (req.headers['transfer-encoding'] || Number(req.headers['content-length'] ?? 0) !== 0) throw error(400);
      } else {
        const parsed = await readBody(req);
        if (!validBody(action, parsed, directory)) throw error(403);
        if (action === 'permission') {
          // El puente asocia permisos solo por ID. Comprobar también el chat.
          const [, , , session, , requestId] = path.split('/');
          if (permissionSession?.(requestId) !== session) throw error(403);
        }
        body = JSON.stringify(parsed);
      }
      if (authorizedToken !== token) throw error(401);
      proxy(req, res, `${path}?${params}`, body);
    } catch (failure) {
      req.resume();
      res.shouldKeepAlive = false;
      if (!res.destroyed && !res.headersSent) answer(res, failure.status ?? 502, { error: 'Solicitud rechazada' });
      else res.destroy();
    }
  });
  server.on('upgrade', (_req, socket) => socket.destroy());
  server.on('connect', (_req, socket) => socket.destroy());
  return {
    server,
    pair() { pairing = { code: secret(), time: now() }; return pairing.code; },
  };
}
