// Solo la vista del chat. Nunca se reproducen órdenes, herramientas ni permisos
// y no se inyectan mensajes antiguos en una sesión nueva del proveedor.
import { join } from 'node:path';
import { readPrivate, writePrivate } from './device.mjs';

// Si hay un turno en curso, conservar los anteriores y excluir la respuesta parcial.
export function visibleMessages(bridge, r, projectMessage) {
  const limit = r.busy ? r.messages.findLastIndex(m => m.role === 'user') : r.messages.length;
  if (limit <= 0) return;
  const context = {agent:r.backendName ?? bridge.backendName(), model:r.model ?? bridge.defaultModel()};
  const live = r.messages.slice(0, limit).filter(m => !m.notice)
    .map(m => projectMessage(m, bridge.state.partsOf(r, m.id), context));
  const messages = [...(r.history ?? []), ...live];
  if (messages.some(m => m.role === 'user' || m.type === 'user')) return messages;
}

export function historyStore(folder, bridge, allowed, identities, projectId, projectMessage) {
  const path = join(folder, 'chats.json');
  const archive = new Map();
  for (const row of readPrivate(path) ?? []) {
    const {session, messages, identity: previous} = row;
    const dir = session.location.directory;
    archive.set(session.id, row);
    if (!allowed(dir) || identities.get(dir) !== previous || !/^ses_[\w-]+$/.test(session.id)) continue;
    const project = {directory:dir, canonical:dir, id:projectId(dir)};
    const record = bridge.state.createSession({directory:dir, project}, session.title, session.id, session.time);
    record.directory = dir;
    record.history = messages;
    if (session.model) record.session.model = session.model;
  }
  let last = '';
  return function save() {
    try {
      const rows = bridge.state.all().filter(r => !r.precreated || r.messages.some(m => m.role === 'user'));
      const stamp = JSON.stringify(rows.map(r => [r.session.id, r.session.time.updated, r.messages.length, r.busy]));
      if (stamp === last) return;
      for (const r of rows) {
        const {id, title, location, model, time} = r.session;
        if (!allowed(location.directory)) continue;
        const messages = visibleMessages(bridge, r, projectMessage);
        if (!messages) continue;
        archive.set(id, {session:{id,title,location,model,time}, identity:identities.get(location.directory), messages});
      }
      writePrivate(path, [...archive.values()]);
      last = stamp;
    } catch {
      console.error('No se pudo actualizar el historial local de OpenCode.');
    }
  };
}
