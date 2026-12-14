import { test } from 'node:test'
import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, writeFileSync, mkdirSync, readdirSync, rmSync, symlinkSync, linkSync, statSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { initBrain, checkBrain, remember } from '../lib/brain.mjs'

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), 'fh-brain-test-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  return dir
}
const sections = ['contextos', 'proyectos', 'decisiones', 'tecnicas', 'forma-de-trabajo']

test('crea un índice y cinco subíndices enlazados e idempotentes', t => {
  const dir = join(fixture(t), 'brain')
  initBrain(dir)
  const index = readFileSync(join(dir, 'MEMORY.md'), 'utf8')
  for (const section of sections) {
    assert.ok(index.includes(`[[${section}/README]]`))
    assert.ok(readFileSync(join(dir, section, 'README.md'), 'utf8').startsWith('# '))
  }
  assert.deepEqual(checkBrain(dir), { ok: true, issues: [] })
  initBrain(dir)
  assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), index)
})

test('conserva íntegro el índice anterior de Foreman y las notas existentes', t => {
  const dir = fixture(t)
  const original = '# Memoria local\n\n## Proyectos\n\n## Decisiones\n\n## Preferencias\n\n- Una nota anterior\n'
  writeFileSync(join(dir, 'MEMORY.md'), original)
  mkdirSync(join(dir, 'contextos'))
  writeFileSync(join(dir, 'contextos/README.md'), '# Contexto propio\n')
  initBrain(dir)
  assert.ok(readFileSync(join(dir, 'MEMORY.md'), 'utf8').startsWith(original))
  assert.equal(readFileSync(join(dir, 'contextos/README.md'), 'utf8'), '# Contexto propio\n')
})

test('remember simple agrega una línea fechada al índice sin cambiar lo anterior', t => {
  const dir = fixture(t)
  initBrain(dir)
  const before = readFileSync(join(dir, 'MEMORY.md'), 'utf8')
  remember(dir, { note: 'Una nota\n  breve' })
  const after = readFileSync(join(dir, 'MEMORY.md'), 'utf8')
  assert.ok(after.startsWith(before))
  assert.match(after, /- \d{4}-\d\d-\d\dT[^\n]+ Una nota breve\n/)
})

test('remember con sección y título crea una nota fechada, con frontmatter y enlace', t => {
  const dir = fixture(t)
  initBrain(dir)
  remember(dir, { section: 'tecnicas', title: 'Una técnica útil', note: 'Primer párrafo.\n\nSegundo párrafo.' })
  const files = readdirSync(join(dir, 'tecnicas')).filter(file => file !== 'README.md')
  assert.equal(files.length, 1)
  const content = readFileSync(join(dir, 'tecnicas', files[0]), 'utf8')
  assert.match(content, /^---\ntitle: "Una técnica útil"\ndate: \d{4}-\d\d-\d\dT[^\n]+\nsection: tecnicas\n---\n/)
  assert.ok(content.includes('Primer párrafo.\n\nSegundo párrafo.'))
  assert.ok(readFileSync(join(dir, 'tecnicas/README.md'), 'utf8').includes(`[[tecnicas/${files[0].slice(0, -3)}]]`))
  assert.deepEqual(checkBrain(dir), { ok: true, issues: [] })
})

test('dos notas con el mismo título no se sobrescriben', t => {
  const dir = fixture(t)
  initBrain(dir)
  remember(dir, { section: 'decisiones', title: 'Elección', note: 'Primera' })
  remember(dir, { section: 'decisiones', title: 'Elección', note: 'Segunda' })
  const notes = readdirSync(join(dir, 'decisiones')).filter(file => file !== 'README.md')
  assert.equal(notes.length, 2)
  assert.ok(notes.some(file => readFileSync(join(dir, 'decisiones', file), 'utf8').includes('Primera')))
  assert.deepEqual(checkBrain(dir), { ok: true, issues: [] })
})

test('checkBrain solo lee y detecta subíndices, enlaces faltantes y notas huérfanas', t => {
  const dir = fixture(t)
  initBrain(dir)
  rmSync(join(dir, 'proyectos/README.md'))
  writeFileSync(join(dir, 'contextos/suelta.md'), '# Suelta\n[[inexistente]]\n')
  const before = readFileSync(join(dir, 'MEMORY.md'), 'utf8')
  const result = checkBrain(dir)
  assert.equal(result.ok, false)
  for (const term of ['proyectos/README', 'inexistente', 'huérfana']) assert.ok(result.issues.some(issue => issue.includes(term)))
  assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), before)
  assert.equal(statSync(join(dir, 'contextos/suelta.md')).isFile(), true)
})

test('una carpeta inexistente se diagnostica sin crearla', t => {
  const dir = join(fixture(t), 'ausente')
  assert.equal(checkBrain(dir).ok, false)
  assert.throws(() => statSync(dir), { code: 'ENOENT' })
})

test('rechaza rutas relativas, secciones ajenas y títulos inseguros antes de escribir', t => {
  assert.throws(() => initBrain('brain'), /absoluta/)
  const dir = fixture(t)
  initBrain(dir)
  const before = readFileSync(join(dir, 'MEMORY.md'), 'utf8')
  for (const section of ['../escape', '.git', 'otro']) assert.throws(() => remember(dir, { section, note: 'dato' }))
  for (const title of ['../escape', '.git', 'a/b', 'a\\b', '', 'a\nb']) assert.throws(() => remember(dir, { title, note: 'dato' }))
  assert.throws(() => remember(dir, { note: '   ' }))
  assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), before)
})

test('no atraviesa enlaces simbólicos en raíz, ancestros o subíndices', t => {
  const base = fixture(t)
  const outside = join(base, 'outside')
  mkdirSync(outside)
  symlinkSync(outside, join(base, 'link'))
  assert.throws(() => initBrain(join(base, 'link', 'brain')), /simbólico/)
  const dir = join(base, 'brain')
  mkdirSync(dir)
  symlinkSync(outside, join(dir, 'contextos'))
  assert.throws(() => initBrain(dir), /simbólico/)
  assert.deepEqual(readdirSync(outside), [])
  assert.equal(checkBrain(dir).ok, false)
})

test('no escribe un MEMORY hardlink ni un subíndice hardlink', t => {
  const base = fixture(t)
  const original = join(base, 'original')
  writeFileSync(original, 'intacto')
  const dir = join(base, 'brain')
  mkdirSync(dir)
  linkSync(original, join(dir, 'MEMORY.md'))
  assert.throws(() => initBrain(dir), /segur|duro/)
  assert.throws(() => remember(dir, { note: 'dato' }), /segur|duro/)
  assert.equal(readFileSync(original, 'utf8'), 'intacto')
})

test('rechaza un brain dentro de Git y no inspecciona sus archivos', t => {
  const dir = fixture(t)
  mkdirSync(join(dir, '.git'))
  writeFileSync(join(dir, '.git/HEAD'), 'ref: refs/heads/example\n')
  assert.throws(() => initBrain(join(dir, 'brain')), /Git/)
  assert.equal(checkBrain(dir).ok, false)
})

test('limita el tamaño de lectura y no sigue enlaces hacia afuera', t => {
  const dir = fixture(t)
  initBrain(dir)
  writeFileSync(join(dir, 'contextos/grande.md'), 'a'.repeat(1024 * 1024 + 1))
  writeFileSync(join(dir, 'contextos/externo.md'), '[[../../fuera]]')
  const result = checkBrain(dir)
  assert.equal(result.ok, false)
  assert.ok(result.issues.some(issue => /límite|grande/.test(issue)))
  assert.ok(result.issues.some(issue => /fuera|inseguro/.test(issue)))
})

test('rechaza un subíndice enlazado sin escribir en su destino', t => {
  const base = fixture(t)
  const dir = join(base, 'brain')
  initBrain(dir)
  const original = join(base, 'original.md')
  writeFileSync(original, '# Intacto\n')
  rmSync(join(dir, 'tecnicas/README.md'))
  linkSync(original, join(dir, 'tecnicas/README.md'))
  assert.throws(() => initBrain(dir), /segur|duro/)
  assert.throws(() => remember(dir, { section: 'tecnicas', note: 'No guardar' }), /segur|duro/)
  assert.equal(readFileSync(original, 'utf8'), '# Intacto\n')
  assert.equal(checkBrain(dir).ok, false)
})

test('acepta títulos sin sección, secciones sin título y enlaces relativos internos', t => {
  const dir = fixture(t)
  initBrain(dir)
  remember(dir, { title: 'Contexto', note: 'Contenido' })
  remember(dir, { section: 'proyectos', note: 'Proyecto' })
  writeFileSync(join(dir, 'tecnicas/README.md'), '# Técnicas\n[[../MEMORY#Índices locales]]\n')
  assert.equal(readdirSync(join(dir, 'contextos')).length, 2)
  assert.equal(readdirSync(join(dir, 'proyectos')).length, 2)
  assert.deepEqual(checkBrain(dir), { ok: true, issues: [] })
})

test('no recorre una carpeta con enlace simbólico durante el diagnóstico', t => {
  const base = fixture(t)
  const dir = join(base, 'brain')
  initBrain(dir)
  const outside = join(base, 'outside')
  mkdirSync(outside)
  writeFileSync(join(outside, 'separada.md'), '[[enlace-no-inspeccionado]]')
  symlinkSync(outside, join(dir, 'contextos/atajo'))
  const result = checkBrain(dir)
  assert.equal(result.ok, false)
  assert.ok(result.issues.some(issue => issue.includes('simbólico')))
  assert.ok(result.issues.every(issue => !issue.includes('enlace-no-inspeccionado')))
})

test('el diagnóstico limita la cantidad total de contenido leído', t => {
  const dir = fixture(t)
  initBrain(dir)
  for (let i = 0; i < 9; i++) writeFileSync(join(dir, 'contextos', `${i}.md`), 'a'.repeat(1024 * 1024))
  const result = checkBrain(dir)
  assert.equal(result.ok, false)
  assert.ok(result.issues.some(issue => issue.includes('límite total')))
})

test('rechaza una nota que excedería el límite del índice sin alterarlo', t => {
  const dir = fixture(t)
  initBrain(dir)
  const index = join(dir, 'MEMORY.md')
  const content = 'a'.repeat(1024 * 1024)
  writeFileSync(index, content)
  assert.throws(() => remember(dir, { note: 'dato' }), /límite/)
  assert.equal(readFileSync(index, 'utf8'), content)
})

test('no crea ni guarda notas en secciones versionadas', t => {
  const dir = fixture(t)
  initBrain(dir)
  mkdirSync(join(dir, 'proyectos/.git'))
  assert.throws(() => initBrain(dir), /Git/)
  assert.throws(() => remember(dir,{note:'dato',section:'proyectos'}), /Git/)
  assert.deepEqual(readdirSync(join(dir,'proyectos')).sort(),['.git','README.md'])
})

test('un índice de sección lleno no deja notas sin enlace', t => {
  const dir = fixture(t)
  initBrain(dir)
  writeFileSync(join(dir,'decisiones/README.md'),'x'.repeat(1024*1024))
  assert.throws(()=>remember(dir,{section:'decisiones',note:'dato'}), /límite/)
  assert.deepEqual(readdirSync(join(dir,'decisiones')),['README.md'])
})
