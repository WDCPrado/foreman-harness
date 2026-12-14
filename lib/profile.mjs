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
    obsidian: input.obsidian ?? 'none',
    clients: strings(input.clients ?? [], 'clientes'),
  };
  if (!['none', 'existing', 'install'].includes(result.obsidian)) throw Error('Obsidian: elige none, existing o install.');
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

function* questions(draft, defaults = {}) {
  const field = (key, question, parse, fallback = defaults[key]) => ({
    field:key, question, default:fallback ?? '', parse:parse ?? (value => text(value,question)),
    save:value => { draft[key] = value; },
  });
  yield field('name','¿Cómo quieres que te llame?');
  yield field('occupation','¿Cuál es tu profesión o trabajo?');
  yield field('description','¿Qué haces y para quién?');
  yield field('tools','¿Qué herramientas usas? Separa con comas (vacío: ninguna)',list,defaults.tools?.join(', '));
  yield field('deliverables','¿Qué entregables produces?');
  yield field('kind','¿Tu trabajo es diseño, desarrollo u otro?', value => {
    const selected = new Map([['diseño','design'],['diseno','design'],['design','design'],['desarrollo','software'],['software','software'],['otro','custom'],['custom','custom']]).get(value.toLowerCase());
    if (!selected) throw Error('Elige diseño, desarrollo u otro.');
    return selected;
  },defaults.kind ?? 'otro');
  yield field('steps','Etapas propuestas: edítalas libremente, separadas con comas', value => {
    const labels = list(value);
    if (!labels.length) throw Error('Indica al menos una etapa.');
    return labels.map(label => ({label}));
  },(defaults.steps?.map(step => step.label) ?? proposals[draft.kind]).join(', '));
  for (const [index,step] of draft.steps.entries()) {
    if (Object.hasOwn(step,'tools')) continue;
    yield {
      field:'steps.'+index+'.tools', question:'Herramientas para «'+step.label+'» (vacío: ninguna)',
      default:defaults.steps?.[index]?.tools?.join(', ') ?? '', parse:list,
      save:value => { step.tools = value; },
    };
  }
  yield field('review','¿Cómo revisas el trabajo y cómo lo entregas?',value=>text(value,'revisión',true));
  yield field('preferences','¿Qué preferencias debemos respetar? (opcional)',value=>text(value,'preferencias',true));
  yield field('brainPath','Memoria existente: ruta absoluta para conectar solo lectura (vacío: memoria aparte)',value=>{
    if (value && !isAbsolute(value)) throw Error('La ruta del brain debe ser absoluta.');
    return value;
  });
  yield field('obsidian','¿Cómo quieres ver tu memoria? none = solo Markdown, existing = usar Obsidian instalado, install = instalar Obsidian si falta con Flatpak de Flathub y registrar la bóveda',value=>{
    const mode = value.toLowerCase();
    if (!['none','existing','install'].includes(mode)) throw Error('Obsidian: elige none, existing o install.');
    return mode;
  },defaults.obsidian ?? 'none');
  yield field('clients','¿En qué clientes publicar skills locales? codex, claude (vacío: ninguno)',value=>{
    const clients = list(value.toLowerCase());
    if (clients.some(client => !['codex','claude'].includes(client))) throw Error('Clientes permitidos: codex, claude.');
    return clients;
  },defaults.clients?.join(', '));
}

// El chat reproduce las respuestas por stdin. No se guarda un perfil hasta la confirmación.
export async function nextQuestion(answers = []) {
  if (!Array.isArray(answers) || answers.some(value => typeof value !== 'string'))
    throw Error('answers debe ser una lista de respuestas de texto.');
  const draft = {};
  let i = 0;
  for (const item of questions(draft)) {
    if (i === answers.length) return {ready:false,field:item.field,question:item.question,default:item.default};
    item.save(item.parse(answers[i++].trim() || item.default));
  }
  if (i !== answers.length) throw Error('Hay respuestas de más.');
  return {ready:true,profile:normalizeProfile(draft)};
}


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
  let defaults = {};
  try {
    process.stdout.write('Tu perfil queda en esta máquina. No incluyas claves ni credenciales. Puedes interrumpir y retomar.\n');
    for (;;) {
      for (const item of questions(draft,defaults)) {
        if (Object.hasOwn(draft,item.field)) continue;
        for (;;) {
          const answerText = await answer(item.question,item.default);
          try { item.save(item.parse(answerText)); break; }
          catch (error) { process.stdout.write(error.message+'\n'); }
        }
        await save();
      }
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
