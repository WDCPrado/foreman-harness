import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, readdir, rm, stat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Readable, Writable } from 'node:stream';
import { interview, normalizeProfile } from '../lib/profile.mjs';

const example = () => ({ name: ' Ana ', occupation: 'Diseñadora', description: 'Identidad visual', tools: ['Figma', ' Figma ', 'Papel'], deliverables: 'PDF y originales', steps: [{ label: 'Explorar', tools: ['Papel'] }, { label: 'Diseñar', tools: ['Figma'] }] });

test('normaliza un perfil libre sin imponer git y sin mutar la entrada', () => {
  const input = example();
  const before = structuredClone(input);
  const profile = normalizeProfile(input);
  assert.equal(profile.name, 'Ana');
  assert.equal(profile.kind, 'custom');
  assert.deepEqual(profile.clients, []);
  assert.deepEqual(profile.tools, ['Figma', 'Papel']);
  assert.deepEqual(profile.steps.map(step => step.id), ['explorar', 'disenar']);
  assert.deepEqual(input, before);
});

test('genera identificadores distintos para etiquetas iguales y conserva identificadores explícitos', () => {
  const input = example();
  input.steps = [{ label: 'Revisión', tools: [] }, { label: 'Revision', tools: [] }, { id: 'entrega-final', label: 'Entregar', tools: [] }];
  assert.deepEqual(normalizeProfile(input).steps.map(step => step.id), ['revision', 'revision-2', 'entrega-final']);
});

test('rechaza perfiles incompletos, IDs inseguros o repetidos y campos con tipos inválidos', () => {
  const invalid = [null, {}, { ...example(), name: '' }, { ...example(), occupation: 1 }, { ...example(), tools: 'Figma' }, { ...example(), steps: [] }, { ...example(), steps: [{ id: '../escape', label: 'Paso', tools: [] }] }, { ...example(), steps: [{ id: 'same', label: 'A', tools: [] }, { id: 'same', label: 'B', tools: [] }] }, { ...example(), brainPath: 'relativo' }, { ...example(), clients: ['otro'] }, { ...example(), kind: 'otro' }, { ...example(), review: {} }];
  for (const input of invalid) assert.throws(() => normalizeProfile(input), /perfil|nombre|profesión|herramientas|etapas|identificador|brain|clientes|tipo|revisión/i);
});

test('conserva opciones explícitas y descarta campos desconocidos', () => {
  const profile = normalizeProfile({ ...example(), review: 'Revisar con el cliente', preferences: 'Español', brainPath: '/tmp/memoria', clients: ['codex', 'claude', 'codex'], kind: 'design', secret: 'no copiar' });
  assert.equal(profile.review, 'Revisar con el cliente');
  assert.equal(profile.brainPath, '/tmp/memoria');
  assert.deepEqual(profile.clients, ['codex', 'claude']);
  assert.equal(profile.secret, undefined);
});

async function runInterview(home, answers) {
  const stdin = Object.getOwnPropertyDescriptor(process, 'stdin');
  const stdout = Object.getOwnPropertyDescriptor(process, 'stdout');
  let output = '';
  const input = Readable.from([answers.join('\n') + '\n']);
  const sink = new Writable({ write(chunk, encoding, done) { output += chunk.toString(); done(); } });
  Object.defineProperty(process, 'stdin', { configurable: true, value: input });
  Object.defineProperty(process, 'stdout', { configurable: true, value: sink });
  try {
    const result = await interview(home);
    return { code: 0, output: output + 'RESULT:' + JSON.stringify(result), errors: '' };
  } catch (error) {
    return { code: 1, output, errors: error.message };
  } finally {
    Object.defineProperty(process, 'stdin', stdin);
    Object.defineProperty(process, 'stdout', stdout);
    input.destroy();
    sink.destroy();
  }
}

test('entrevista en español, muestra resumen y devuelve el perfil sin escribirlo ni tocar el brain', async () => {
  const home = await mkdtemp(join(tmpdir(), 'fh-profile-'));
  try {
    const result = await runInterview(home, ['Ana', 'Diseñadora', 'Identidad visual', 'Figma, Papel', 'PDF', 'diseño', '', 'Papel', 'Figma', '', '', 'Revisión con cliente y envío por correo', 'Español', '', 'none', 'codex', 'sí']);
    assert.equal(result.code, 0, result.errors + result.output);
    const profile = JSON.parse(result.output.split('RESULT:')[1]);
    assert.equal(profile.kind, 'design');
    assert.equal(profile.steps.length, 4);
    assert.deepEqual(profile.clients, ['codex']);
    assert.match(result.output, /Resumen/);
    assert.ok(result.output.indexOf('Resumen') < result.output.indexOf('Confirmar'));
    assert.deepEqual(await readdir(home), ['profile.draft.json']);
    assert.equal((await stat(join(home, 'profile.draft.json'))).mode & 0o777, 0o600);
  } finally { await rm(home, { recursive: true, force: true }); }
});

test('conserva respuestas al interrumpirse y retoma desde la pregunta pendiente', async () => {
  const home = await mkdtemp(join(tmpdir(), 'fh-profile-'));
  try {
    const interrupted = await runInterview(home, ['Ana', 'Artesana']);
    assert.equal(interrupted.code, 1);
    assert.match(interrupted.errors, /interrumpida/i);
    assert.equal(JSON.parse(await readFile(join(home, 'profile.draft.json'), 'utf8')).name, 'Ana');
    const resumed = await runInterview(home, ['Cerámica', 'Arcilla', 'Piezas', 'otro', 'Modelar, Cocer', 'Arcilla', '', 'Revisar y entregar en mano', '', '', 'none', '', 'sí']);
    assert.equal(resumed.code, 0, resumed.errors + resumed.output);
    const profile = JSON.parse(resumed.output.split('RESULT:')[1]);
    assert.equal(profile.name, 'Ana');
    assert.deepEqual(profile.steps.map(step => step.label), ['Modelar', 'Cocer']);
    assert.doesNotMatch(resumed.output, /¿Cómo quieres que te llame/);
  } finally { await rm(home, { recursive: true, force: true }); }
});

test('cancelar conserva el borrador y exige confirmación explícita al retomar', async () => {
  const home = await mkdtemp(join(tmpdir(), 'fh-profile-'));
  try {
    const result = await runInterview(home, ['Ana', 'Artesana', 'Cerámica', '', 'Piezas', 'otro', 'Modelar', '', 'Revisar y entregar', '', '', 'none', '', 'no']);
    assert.equal(result.code, 1);
    assert.match(result.errors, /sin confirmar/);
    const resumed = await runInterview(home, ['sí']);
    assert.equal(resumed.code, 0, resumed.errors);
    assert.doesNotMatch(resumed.output, /¿Cuál es tu profesión/);
  } finally { await rm(home, { recursive: true, force: true }); }
});

test('permite editar el resumen y vuelve a pedir confirmación', async () => {
  const home = await mkdtemp(join(tmpdir(), 'fh-profile-'));
  try {
    const result = await runInterview(home, ['Ana', 'Artesana', 'Cerámica', '', 'Piezas', 'otro', 'Modelar', '', 'Revisar y entregar', '', '', 'none', '', 'editar', 'Eva', '', '', '', '', '', '', '', '', '', '', '', '', 'sí']);
    assert.equal(result.code, 0, result.errors + result.output);
    assert.equal(JSON.parse(result.output.split('RESULT:')[1]).name, 'Eva');
    assert.equal((result.output.match(/Resumen del perfil/g) ?? []).length, 2);
  } finally { await rm(home, { recursive: true, force: true }); }
});

test('las preguntas del agente y la entrevista de terminal usan el mismo perfil y piden elegir Obsidian', async t => {
  const home = await mkdtemp(join(tmpdir(), 'fh-interview-'));
  t.after(() => rm(home,{recursive:true,force:true}));
  const { nextQuestion } = await import('../lib/profile.mjs');
  const answers = ['Luz','Diseñadora','Identidad','Figma','SVG','diseño','Ilustrar','Figma','Prueba','Español',''];
  assert.equal((await nextQuestion([])).field,'name');
  const question = await nextQuestion(answers);
  assert.equal(question.field,'obsidian');
  assert.match(question.question,/Obsidian/);
  assert.equal(question.default,'none');
  await assert.rejects(nextQuestion([...answers,'desconocido']),/Obsidian/);
  for (const mode of ['none','existing','install']) {
    const next = await nextQuestion([...answers,mode,'codex']);
    assert.equal(next.ready,true);
    assert.equal(next.profile.obsidian,mode);
  }
  const input = [...answers,'existing','claude'];
  const terminal = await runInterview(home,[...input,'sí']);
  assert.equal(terminal.code,0,terminal.errors);
  assert.deepEqual((await nextQuestion(input)).profile,JSON.parse(terminal.output.split('RESULT:')[1]));
});

test('un perfil anterior conserva Markdown y ningún valor desconocido autoriza instalar', () => {
  assert.equal(normalizeProfile(example()).obsidian,'none');
  assert.throws(()=>normalizeProfile({...example(),obsidian:true}),/Obsidian/);
  assert.throws(()=>normalizeProfile({...example(),obsidian:'auto'}),/Obsidian/);
});
