import { constants } from 'node:fs';
import { open } from 'node:fs/promises';
import { isAbsolute, join } from 'node:path';
import { createInterface } from 'node:readline';

function text(value, label, optional = false) {
  if (typeof value !== 'string' || (!optional && !value.trim())) throw new Error(`Perfil: ${label} debe ser texto${optional ? '' : ' no vacío'}.`);
  if (/[\u0000-\u0008\u000b-\u001f\u007f]/u.test(value)) throw new Error(`Perfil: ${label} contiene caracteres de control.`);
  return value.trim();
}

function strings(value, label) {
  if (!Array.isArray(value)) throw new Error(`Perfil: ${label} debe ser una lista.`);
  return [...new Set(value.map(item => text(item, label)))];
}

function slug(label) {
  return label.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'paso';
}

export function normalizeProfile(input) {
  if (!input || typeof input !== 'object' || Array.isArray(input)) throw new Error('Perfil: se esperaba un objeto JSON.');
  const result = {
    name: text(input.name, 'nombre'),
    occupation: text(input.occupation, 'profesión'),
    description: text(input.description, 'descripción'),
    tools: strings(input.tools, 'herramientas'),
    deliverables: text(input.deliverables, 'entregables'),
    kind: input.kind ?? 'custom',
    clients: strings(input.clients ?? [], 'clientes'),
  };
  if (!['software', 'design', 'custom'].includes(result.kind)) throw new Error('Perfil: tipo de trabajo inválido.');
  if (result.clients.some(client => !['codex', 'claude'].includes(client))) throw new Error('Perfil: clientes permitidos: codex, claude.');
  if (!Array.isArray(input.steps) || !input.steps.length) throw new Error('Perfil: indica al menos una de tus etapas.');
  const ids = new Set();
  for (const step of input.steps) {
    if (!step || typeof step !== 'object' || Array.isArray(step)) throw new Error('Perfil: etapa inválida.');
    if (step.id !== undefined) {
      if (typeof step.id !== 'string' || !/^[a-z0-9][a-z0-9_-]{0,79}$/.test(step.id) || ids.has(step.id)) throw new Error('Perfil: identificador de etapa inseguro o repetido.');
      ids.add(step.id);
    }
  }
  result.steps = input.steps.map(step => {
    const label = text(step.label, 'etiqueta de etapa');
    let id = step.id;
    if (id === undefined) {
      const base = slug(label).slice(0, 70);
      id = base;
      let suffix = 2;
      while (ids.has(id)) id = `${base}-${suffix++}`;
      ids.add(id);
    }
    const prepared = { id, label, tools: strings(step.tools ?? [], 'herramientas de la etapa') };
    if (step.extensions !== undefined) {
      prepared.extensions = strings(step.extensions, 'extensiones');
      if (!prepared.extensions.length || !prepared.extensions.every(ext => /^[a-z0-9]+$/.test(ext))) throw Error('Extensiones inválidas');
    }
    return prepared;
  });
  for (const [field, label] of [['review', 'revisión'], ['preferences', 'preferencias']]) {
    if (input[field] !== undefined) result[field] = text(input[field], label, true);
  }
  if (input.brainPath !== undefined && input.brainPath !== '') {
    result.brainPath = text(input.brainPath, 'ruta del brain');
    if (!isAbsolute(result.brainPath)) throw new Error('Perfil: la ruta del brain debe ser absoluta.');
  }
  return result;
}

const proposals = {
  design: ['Explorar', 'Diseñar', 'Revisar', 'Entregar'],
  software: ['Definir', 'Implementar', 'Probar', 'Revisar', 'Entregar'],
  custom: ['Preparar', 'Realizar', 'Revisar', 'Entregar'],
};
const list = value => value.split(',').map(item => item.trim()).filter(Boolean);

export async function interview(home) {
  const draftPath = join(home, 'profile.draft.json');
  let draft;
  try {
    const file = await open(draftPath, constants.O_RDONLY | constants.O_NOFOLLOW);
    try { draft = JSON.parse(await file.readFile('utf8')); } finally { await file.close(); }
    if (!draft || typeof draft !== 'object' || Array.isArray(draft)) throw new Error('Formato de borrador inválido.');
  } catch (error) {
    if (error.code !== 'ENOENT') throw new Error(`No se pudo leer el borrador del perfil: ${error.message}`, { cause: error });
    draft = {};
  }
  const terminal = createInterface({ input: process.stdin, output: process.stdout, terminal: Boolean(process.stdin.isTTY && process.stdout.isTTY) });
  const lines = terminal[Symbol.asyncIterator]();
  const save = async () => {
    const file = await open(draftPath, constants.O_WRONLY | constants.O_CREAT | constants.O_TRUNC | constants.O_NOFOLLOW, 0o600);
    try {
      await file.chmod(0o600);
      await file.writeFile(`${JSON.stringify(draft, null, 2)}\n`);
    } finally { await file.close(); }
  };
  const answer = async (question, fallback = '') => {
    process.stdout.write(`${question}${fallback ? ` [${fallback}]` : ''}: `);
    const next = await lines.next();
    if (next.done) throw new Error('Entrevista interrumpida. Ejecuta setup otra vez para retomarla.');
    return next.value.trim() || fallback;
  };
  const ask = async (key, question, parse = value => text(value, question), fallback = '') => {
    if (Object.hasOwn(draft, key)) return draft[key];
    for (;;) {
      const value = await answer(question, fallback);
      try { draft[key] = parse(value); } catch (error) { process.stdout.write(`${error.message}\n`); continue; }
      await save();
      return draft[key];
    }
  };
  let defaults = {};
  try {
    process.stdout.write('Tu perfil queda en esta máquina. No incluyas claves ni credenciales. Puedes interrumpir y retomar.\n');
    for (;;) {
      await ask('name', '¿Cómo quieres que te llame?', undefined, defaults.name);
      await ask('occupation', '¿Cuál es tu profesión o trabajo?', undefined, defaults.occupation);
      await ask('description', '¿Qué haces y para quién?', undefined, defaults.description);
      await ask('tools', '¿Qué herramientas usas? Separa con comas (vacío: ninguna)', list, defaults.tools?.join(', '));
      await ask('deliverables', '¿Qué entregables produces?', undefined, defaults.deliverables);
      const kind = await ask('kind', '¿Tu trabajo es diseño, desarrollo u otro?', value => {
        const selected = { 'diseño': 'design', diseno: 'design', design: 'design', desarrollo: 'software', software: 'software', otro: 'custom', custom: 'custom' }[value.toLowerCase()];
        if (!selected) throw new Error('Elige diseño, desarrollo u otro.');
        return selected;
      }, defaults.kind ?? 'otro');
      if (!Object.hasOwn(draft, 'steps')) {
        const suggested = (defaults.steps?.map(step => step.label) ?? proposals[kind]).join(', ');
        await ask('steps', 'Etapas propuestas: edítalas libremente, separadas con comas', value => {
          const labels = list(value);
          if (!labels.length) throw new Error('Indica al menos una etapa.');
          return labels.map(label => ({ label }));
        }, suggested);
      }
      for (const [index, step] of draft.steps.entries()) {
        if (Object.hasOwn(step, 'tools')) continue;
        step.tools = list(await answer(`Herramientas para «${step.label}» (vacío: ninguna)`, defaults.steps?.[index]?.tools?.join(', ') ?? ''));
        await save();
      }
      await ask('review', '¿Cómo revisas el trabajo y cómo lo entregas?', value => text(value, 'revisión', true), defaults.review);
      await ask('preferences', '¿Qué preferencias debemos respetar? (opcional)', value => text(value, 'preferencias', true), defaults.preferences);
      await ask('brainPath', 'Memoria existente: ruta absoluta para conectar solo lectura (vacío: memoria aparte)', value => {
        if (value && !isAbsolute(value)) throw new Error('La ruta del brain debe ser absoluta.');
        return value;
      }, defaults.brainPath);
      await ask('clients', '¿En qué clientes publicar skills locales? codex, claude (vacío: ninguno)', value => {
        const clients = list(value.toLowerCase());
        if (clients.some(client => !['codex', 'claude'].includes(client))) throw new Error('Clientes permitidos: codex, claude.');
        return clients;
      }, defaults.clients?.join(', '));
      const profile = normalizeProfile(draft);
      process.stdout.write(`\nResumen del perfil:\n${JSON.stringify(profile, null, 2)}\n`);
      for (;;) {
        const confirmation = (await answer('Confirmar perfil: sí / editar / cancelar', 'cancelar')).toLowerCase();
        if (['sí', 'si', 's'].includes(confirmation)) return profile;
        if (confirmation === 'editar') {
          defaults = profile;
          draft = {};
          await save();
          break;
        }
        if (['cancelar', 'no', 'n'].includes(confirmation)) throw new Error('Perfil sin confirmar. El borrador se conserva para retomarlo.');
        process.stdout.write('Responde sí, editar o cancelar.\n');
      }
    }
  } finally { terminal.close(); }
}
