import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { createSkill, linkSkill, improve, adopt } from '../lib/skills.mjs';

function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-skills-test-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return { root, home: path.join(root, 'private') };
}
const spec = { name: 'check-output', description: 'Comprueba "salidas": antes de entregar.\nSin publicar.', steps: ['Ejecuta la comprobación acotada.', 'Compara el resultado con el criterio de aceptación.'] };

test('crea una skill privada con YAML seguro y repetir la entrada no escribe', t => {
  const { home } = fixture(t);
  const first = createSkill(home, spec);
  assert.equal(first.created, true);
  const text = fs.readFileSync(first.path, 'utf8');
  assert.ok(text.includes(`description: ${JSON.stringify(spec.description)}`));
  assert.ok(text.includes('1. Ejecuta la comprobación acotada.'));
  for (const item of [home, path.join(home, 'skills'), path.dirname(first.path)]) assert.equal(fs.statSync(item).mode & 0o777, 0o700);
  assert.equal(fs.statSync(first.path).mode & 0o777, 0o600);
  const before = fs.statSync(first.path).mtimeMs;
  assert.equal(createSkill(home, spec).created, false);
  assert.equal(fs.statSync(first.path).mtimeMs, before);
  assert.throws(() => createSkill(home, { ...spec, description: 'Otro contenido' }), /existe/i);
  assert.equal(fs.readFileSync(first.path, 'utf8'), text);
});

test('rechaza nombres, descripciones y pasos inválidos antes de crear archivos', t => {
  const { home } = fixture(t);
  for (const name of ['../escape', '/absolute', 'Mayuscula', '-leading', 'trailing-', 'a'.repeat(64), '', 'a/b']) assert.throws(() => createSkill(home, { ...spec, name }));
  for (const value of [{ ...spec, steps: [] }, { ...spec, steps: [''] }, { ...spec, steps: [123] }, { ...spec, description: '' }]) assert.throws(() => createSkill(home, value));
  assert.equal(fs.existsSync(home), false);
});

test('no sigue symlinks en el home, sus ancestros, el catálogo ni el archivo', t => {
  const { root, home } = fixture(t);
  const outside = path.join(root, 'outside'); fs.mkdirSync(outside);
  fs.symlinkSync(outside, home);
  assert.throws(() => createSkill(home, spec), /simbólico/i);
  assert.throws(() => createSkill(path.join(home, 'nested'), spec), /simbólico/i);
  fs.unlinkSync(home); fs.mkdirSync(home); fs.symlinkSync(outside, path.join(home, 'skills'));
  assert.throws(() => createSkill(home, spec), /simbólico/i);
  fs.unlinkSync(path.join(home, 'skills'));
  createSkill(home, spec);
  const file = path.join(home, 'skills', spec.name, 'SKILL.md'); fs.unlinkSync(file);
  const sentinel = path.join(outside, 'sentinel'); fs.writeFileSync(sentinel, 'no cambiar'); fs.symlinkSync(sentinel, file);
  assert.throws(() => createSkill(home, spec), /simbólico/i);
  assert.equal(fs.readFileSync(sentinel, 'utf8'), 'no cambiar');
});

test('enlaza ambos clientes solo dentro de un HOME temporal y jamás pisa', t => {
  const { root, home } = fixture(t);
  createSkill(home, spec);
  const script = `import fs from 'node:fs'; import assert from 'node:assert/strict'; import path from 'node:path'; import {linkSkill} from ${JSON.stringify(new URL('../lib/skills.mjs', import.meta.url).href)};
    const home = ${JSON.stringify(home)};
    assert.throws(() => linkSkill(home, 'check-output', ['other']));
    const first = linkSkill(home, 'check-output', ['codex', 'claude']);
    assert.equal(first.links.length, 2);
    for (const link of first.links) { assert.equal(link.created, true); assert.ok(link.path.startsWith(process.env.HOME + '/')); assert.equal(fs.readlinkSync(link.path), path.join(home, 'skills/check-output')); }
    assert.ok(linkSkill(home, 'check-output', ['codex', 'claude']).links.every(x => !x.created));
    const target = first.links[0].path; fs.unlinkSync(target); fs.mkdirSync(target);
    assert.throws(() => linkSkill(home, 'check-output', ['codex']), /existe/i);
    fs.rmdirSync(target); fs.rmdirSync(path.dirname(target)); fs.symlinkSync(${JSON.stringify(root)}, path.dirname(target));
    assert.throws(() => linkSkill(home, 'check-output', ['codex']), /simbólico/i);`;
  const userHome = path.join(root, 'user'); fs.mkdirSync(userHome);
  const childEnv = { ...process.env, HOME: userHome }; delete childEnv.NODE_TEST_CONTEXT;
  const result = spawnSync(process.execPath, ['--input-type=module', '-e', script], { env: childEnv, encoding: 'utf8' });
  assert.equal(result.status, 0, result.stderr);
});

test('solo fallos repetidos en trabajos distintos proponen borradores útiles y no copian datos privados', t => {
  const { home } = fixture(t);
  const event = { action: 'test PRIVATE-TOKEN', step: '/private/project/customer', result: 'failed', error: 'secret-password', input: 'private body' };
  assert.deepEqual(improve(home, [{ ...event, work: 'work-secret-111' }]), []);
  assert.deepEqual(improve(home, [{ ...event, work: 'work-secret-111' }, { ...event, work: 'work-secret-111' }]), []);
  assert.deepEqual(improve(home, [{ ...event, work: 'work-secret-111' }, { ...event, work: 'work-secret-222', result: 'ok' }]), []);
  const events = [{ ...event, work: 'work-secret-111' }, { ...event, work: 'work-secret-222', result: 'blocked' }];
  const [draft] = improve(home, events);
  assert.equal(draft.created, true);
  assert.equal(draft.status, 'draft');
  assert.equal(draft.occurrences, 2);
  assert.equal(fs.existsSync(path.join(home, 'skills')), false);
  const content = fs.readFileSync(draft.path, 'utf8');
  for (const secret of ['PRIVATE-TOKEN', '/private/project/customer', 'secret-password', 'private body', 'work-secret-111', 'work-secret-222']) assert.ok(!content.includes(secret));
  const data = JSON.parse(content);
  assert.ok(data.spec.steps.length >= 3);
  assert.ok(data.spec.steps.some(step => /fall|reproduc|comprob/i.test(step)));
  assert.equal(fs.statSync(draft.path).mode & 0o777, 0o600);
  assert.equal(improve(home, events.toReversed())[0].created, false);
  assert.throws(() => adopt(home, '../escape'));
  const accepted = adopt(home, draft.name);
  assert.equal(accepted.created, true);
  assert.equal(adopt(home, draft.name).created, false);
  assert.equal(JSON.parse(fs.readFileSync(draft.path, 'utf8')).status, 'draft');
});

test('la adopción valida el nombre del borrador y no sobrescribe una skill existente', t => {
  const { home } = fixture(t);
  const [draft] = improve(home, [1, 2].map(work => ({ work: String(work), action: 'build', step: 'verify', result: 'failed' })));
  createSkill(home, { ...spec, name: draft.name });
  assert.throws(() => adopt(home, draft.name), /existe/i);
  const data = JSON.parse(fs.readFileSync(draft.path, 'utf8')); data.spec.name = 'different'; fs.writeFileSync(draft.path, JSON.stringify(data));
  assert.throws(() => adopt(home, draft.name), /borrador/i);
});

test('eventos inválidos se rechazan sin producir propuestas', t => {
  const { home } = fixture(t);
  for (const events of [null, {}, [{ work: 'a', action: '', step: 'x', result: 'failed' }], [{ work: 'a', action: 'test', step: 'x', result: 'unknown' }]]) assert.throws(() => improve(home, events));
  assert.equal(fs.existsSync(home), false);
});
