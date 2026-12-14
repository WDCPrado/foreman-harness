import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const cli = fileURLToPath(new URL('../bin/fh.mjs', import.meta.url));
const profile = {
  name: 'Ana Diseñadora',
  occupation: 'Diseñadora',
  description: 'Diseña identidades visuales',
  tools: ['Figma'],
  deliverables: 'Marca',
  steps: [
    { id: 'brief', label: 'Brief', tools: ['Figma'] },
    { id: 'export', label: 'Exportar', tools: [] },
  ],
};

function workspace(t) {
  const root = mkdtempSync(join(tmpdir(), 'fh-flow-test-'));
  const cwd = join(root, 'project');
  const home = join(root, 'private');
  mkdirSync(cwd);
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const options = { cwd, env: { ...process.env, HOME: root, FH_HOME: home }, encoding: 'utf8', timeout: 5000 };

  function run(command, payload, rejected = false) {
    let output;
    let failure;
    try {
      output = execFileSync(process.execPath, [cli, ...command], {
        ...options,
        input: JSON.stringify(payload),
        stdio: ['pipe', 'pipe', 'pipe'],
      });
    } catch (error) {
      failure = error;
    }
    if (rejected === true || (rejected === 'either' && failure)) {
      assert.ok(failure, 'La acción prohibida debe salir con error');
      assert.ok(Number.isInteger(failure.status) && failure.status !== 0, 'Debe devolver un exit code no cero');
      assert.doesNotThrow(() => JSON.parse(failure.stderr), 'El rechazo debe entregar JSON en stderr');
      return JSON.parse(failure.stderr);
    }
    if (failure) assert.fail(`El CLI debe ejecutar ${command.join(' ')}: ${failure.stderr ?? failure.message}`);
    assert.doesNotThrow(() => JSON.parse(output), 'El resultado debe entregar JSON en stdout');
    return JSON.parse(output);
  }

  return {
    cwd,
    home,
    setup: () => run(['setup', '--json'], profile),
    execute: (payload) => run(['execute'], { work: 'W-1', ...payload }),
    reject: (payload) => run(['execute'], { work: 'W-1', ...payload }, true),
    retry: (payload) => run(['execute'], { work: 'W-1', ...payload }, 'either'),
    query: () => run(['query'], { work: 'W-1' }),
  };
}

function expectHistoryEntry(state, action, result) {
  assert.ok(state.history.some((entry) => entry.action === action && entry.result === result),
    `El historial debe registrar ${action} como ${result}`);
}

test('Dado un flujo Brief → Exportar, cuando se crea, inicia y entrega cada paso con evidencia, entonces termina Done y recupera su estado entre procesos', (t) => {
  const app = workspace(t);
  app.setup();
  assert.equal(app.execute({ action: 'create', title: 'Marca' }).status, 'Todo');
  assert.equal(app.query().status, 'Todo');
  const started = app.execute({ action: 'start' });
  assert.equal(started.status, 'In Progress');
  assert.equal(started.step, 'brief');
  assert.equal(app.query().step, 'brief');
  app.execute({ action: 'complete', step: 'brief', evidence: 'Acuerdo de identidad aprobado' });
  const exporting = app.query();
  assert.equal(exporting.status, 'In Progress');
  assert.equal(exporting.step, 'export');
  assert.ok(exporting.actions.every((action) => typeof action === 'string'));
  assert.equal(app.execute({ action: 'complete', step: 'export', evidence: 'Archivos SVG y PDF entregados' }).status, 'Done');
  const finished = app.query();
  assert.equal(finished.status, 'Done');
  expectHistoryEntry(finished, 'create', 'ok');
  expectHistoryEntry(finished, 'start', 'ok');
  assert.equal(finished.history.filter((entry) => entry.action === 'complete' && entry.result === 'ok').length, 2);
});

test('Dado un trabajo pendiente o en Brief, cuando se intenta entregar antes de iniciar o saltar a Exportar [bordes: antes y después de iniciar], entonces se bloquea y queda registrado', (t) => {
  const app = workspace(t);
  app.setup();
  app.execute({ action: 'create', title: 'Marca' });
  app.reject({ action: 'complete', step: 'brief', evidence: 'Acuerdo' });
  const pending = app.query();
  assert.equal(pending.status, 'Todo');
  expectHistoryEntry(pending, 'complete', 'blocked');
  app.execute({ action: 'start' });
  app.reject({ action: 'complete', step: 'export', evidence: 'Archivo prematuro' });
  const state = app.query();
  assert.equal(state.status, 'In Progress');
  assert.equal(state.step, 'brief');
  assert.equal(state.history.filter((entry) => entry.action === 'complete' && entry.result === 'blocked').length, 2);
});

test('Dado Brief activo, cuando se entrega sin evidencia [bordes: ausente y vacía], entonces se bloquea y permite volver a entregar con evidencia', (t) => {
  const app = workspace(t);
  app.setup();
  app.execute({ action: 'create', title: 'Marca' });
  app.execute({ action: 'start' });
  for (const payload of [{ action: 'complete', step: 'brief' }, { action: 'complete', step: 'brief', evidence: '' }]) {
    app.reject(payload);
    const state = app.query();
    assert.equal(state.status, 'In Progress');
    assert.equal(state.step, 'brief');
    expectHistoryEntry(state, 'complete', 'blocked');
  }
  app.execute({ action: 'complete', step: 'brief', evidence: 'Acuerdo revisado' });
  assert.equal(app.query().step, 'export');
});

test('Dado un trabajo que ya avanzó a Exportar, cuando se reintenta crearlo con el mismo identificador, entonces conserva el avance y el historial anterior', (t) => {
  const app = workspace(t);
  app.setup();
  app.execute({ action: 'create', title: 'Marca' });
  app.execute({ action: 'start' });
  app.execute({ action: 'complete', step: 'brief', evidence: 'Acuerdo' });
  const before = app.query();
  // El contrato permite rechazar un duplicado o responder idempotentemente; nunca reiniciar el trabajo.
  app.retry({ action: 'create', title: 'Otro título' });
  const after = app.query();
  assert.equal(after.status, 'In Progress');
  assert.equal(after.step, 'export');
  assert.deepEqual(after.history.slice(0, before.history.length), before.history);
});

test('Dado Brief ya entregado, cuando se reintenta su entrega, entonces Exportar sigue pendiente y se conserva la entrega anterior', (t) => {
  const app = workspace(t);
  app.setup();
  app.execute({ action: 'create', title: 'Marca' });
  app.execute({ action: 'start' });
  app.execute({ action: 'complete', step: 'brief', evidence: 'Acuerdo original' });
  const before = app.query();
  app.retry({ action: 'complete', step: 'brief', evidence: 'Entrega repetida' });
  const after = app.query();
  assert.equal(after.status, 'In Progress');
  assert.equal(after.step, 'export');
  assert.deepEqual(after.history.slice(0, before.history.length), before.history);
  assert.equal(after.history.filter((entry) => entry.action === 'complete' && entry.result === 'ok').length, 1);
});

test('Dado una diseñadora que usa Figma, cuando configura y trabaja sin Git, entonces guarda el perfil y el brain en FH_HOME y no deja datos en la carpeta del proyecto', (t) => {
  const app = workspace(t);
  app.setup();
  const storedProfile = JSON.parse(readFileSync(join(app.home, 'profile.json'), 'utf8'));
  assert.ok(JSON.stringify(storedProfile).includes(profile.name));
  assert.ok(JSON.stringify(storedProfile).includes('Figma'));
  assert.ok(readFileSync(join(app.home, 'brain', 'MEMORY.md'), 'utf8').trim().length > 0);
  app.execute({ action: 'create', title: 'Marca' });
  app.execute({ action: 'start' });
  app.execute({ action: 'complete', step: 'brief', evidence: 'Acuerdo en Figma' });
  app.execute({ action: 'complete', step: 'export', evidence: 'Marca exportada' });
  assert.equal(app.query().status, 'Done');
  assert.deepEqual(readdirSync(app.cwd), []);
});
