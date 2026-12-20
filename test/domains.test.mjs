import test from 'node:test'
import assert from 'node:assert/strict'
import { isDeepStrictEqual } from 'node:util'
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync, readdirSync, lstatSync, readlinkSync, symlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { spawnSync } from 'node:child_process'

const cli = fileURLToPath(new URL('../bin/fh.mjs', import.meta.url))
const available = ['software', 'finance', 'ai-research', 'clinical-operations']
const mixed = 'Implementa tests para la agenda de la clínica y el presupuesto'
const profile = { name:'Ana', occupation:'Desarrolladora', description:'Software de agenda',
  kind:'software', tools:[], deliverables:'Aplicación', clients:[], obsidian:'none',
  steps:[{id:'brief', label:'Brief', tools:[]}] }
const sorted = ids => [...ids].sort()

// Tabla de decisión (sin objetivo de optimización): señales completas → selección;
// elección explícita → esa selección, incluso vacía; nunca dominios sin instalar.
// La tabla de ejemplos es independiente del vocabulario/algoritmo del producto.
const cases = [
  {prompt:mixed, expected:['software', 'clinical-operations', 'finance']},
  {prompt:'Noticias de IA', expected:['ai-research']},
  {prompt:'la farmacia', expected:[]},
  {prompt:'Hola, buen día', expected:[]},
  {prompt:'', expected:[]},
  {prompt:'presupuesto', expected:['finance']},
  {prompt:'clínica', expected:['clinical-operations']},
  {prompt:'tests', expected:['software']},
  {prompt:'presupuestoso testsofobia preclínicamente', expected:[]},
  {prompt:'IA, ia; IA!', expected:['ai-research']},
]
function restriccionesDominios({installed, expected}, {domains:selected}) {
  if (!Array.isArray(selected)) return ['La selección debe ser una lista de dominios']
  return [
    ...(new Set(selected).size === selected.length ? [] : ['Hay dominios repetidos']),
    ...selected.filter(id => !installed.includes(id)).map(id => `No está instalado: ${id}`),
    ...expected.filter(id => !selected.includes(id)).map(id => `Falta el dominio: ${id}`),
    ...selected.filter(id => !expected.includes(id)).map(id => `Sobra el dominio: ${id}`),
  ]
}

test('Modelo · selección de dominios instalados', () => {
  const input = {installed:['software', 'finance'], expected:['finance']}
  if (!isDeepStrictEqual(restriccionesDominios(input, {domains:['finance']}), [])) throw new Error('La selección manual válida debe ser factible')
  if (!isDeepStrictEqual(restriccionesDominios(input, {domains:['software', 'ai-research']}),
    ['No está instalado: ai-research', 'Falta el dominio: finance', 'Sobra el dominio: software', 'Sobra el dominio: ai-research']))
    throw new Error('El modelo debe detectar faltantes, sobrantes y dominios sin instalar')
  if (!isDeepStrictEqual(restriccionesDominios(input, {domains:['finance', 'finance']}), ['Hay dominios repetidos']))
    throw new Error('El modelo debe detectar duplicados')
})


// Catálogo: el perfil no instala dominios por sí mismo; init añade solo el elegido.
function restriccionesCatalogo(expected, actual) {
  return ['available', 'installed'].flatMap(key =>
    Array.isArray(actual[key]) && isDeepStrictEqual(sorted(actual[key]), sorted(expected[key]))
      ? [] : [`Catálogo incorrecto: ${key}`])
}
// Plan, reinit y entradas inseguras deben conservar los archivos observados.
function restriccionesConservacion(before, after) {
  return isDeepStrictEqual(before, after) ? [] : ['Se alteraron archivos que debían conservarse']
}
function restriccionesRechazo(result) {
  let error
  try { error = JSON.parse(result.stderr).error } catch {}
  return [
    ...(result.status === 1 ? [] : ['La operación prohibida no fue rechazada']),
    ...(typeof error === 'string' && error && !error.includes('Comando desconocido')
      ? [] : ['Falta un error de validación del comando']),
  ]
}
// El contexto puede incluir guías elegidas; memorias, notas y prompt quedan fuera.
function restriccionesContenido({include, exclude}, output) {
  const text = typeof output === 'string' ? output : JSON.stringify(output)
  return [
    ...include.filter(item => !text.includes(item)).map(item => `Falta contenido: ${item}`),
    ...exclude.filter(item => text.includes(item)).map(item => `Se filtró contenido: ${item}`),
  ]
}
// Elegir/cambiar dominios conserva la etapa y deja la selección en la historia.
function restriccionesTrabajo(input, job) {
  const errors = restriccionesDominios(input, job)
  if (input.step !== undefined && job.step !== input.step) errors.push('Se perdió la etapa actual')
  if (input.status !== undefined && job.status !== input.status) errors.push('Se perdió el estado actual')
  if (input.steps !== undefined && !isDeepStrictEqual(job.steps, input.steps)) errors.push('No se usaron las etapas del dominio')
  const action = input.creation ? 'create' : input.change ? 'domains' : null
  if (action) {
    const event = job.history?.findLast(event => event.action === action && event.result === 'ok')
    if (!event || restriccionesDominios(input, event).length) errors.push('Falta la selección en la historia')
  }
  return errors
}

test('Modelo · catálogo de dominios', () => {
  if (!isDeepStrictEqual(restriccionesCatalogo({available:['finance'], installed:[]}, {available:['finance'], installed:[]}), [])) throw new Error('Catálogo manual válido')
  if (!isDeepStrictEqual(restriccionesCatalogo({available:['finance'], installed:[]}, {available:[], installed:['finance']}), ['Catálogo incorrecto: available', 'Catálogo incorrecto: installed'])) throw new Error('Catálogo manual inválido')
})

test('Modelo · conservación de archivos', () => {
  if (!isDeepStrictEqual(restriccionesConservacion({guide:'local'}, {guide:'local'}), [])) throw new Error('Conservación manual válida')
  if (!isDeepStrictEqual(restriccionesConservacion({guide:'local'}, {guide:'plantilla'}), ['Se alteraron archivos que debían conservarse'])) throw new Error('Conservación manual inválida')
})

test('Modelo · rechazo de operaciones inseguras', () => {
  if (!isDeepStrictEqual(restriccionesRechazo({status:1, stderr:'{"error":"ID inseguro"}'}), [])) throw new Error('Rechazo manual válido')
  if (!isDeepStrictEqual(restriccionesRechazo({status:0, stderr:'{}'}), ['La operación prohibida no fue rechazada', 'Falta un error de validación del comando'])) throw new Error('Rechazo manual inválido')
})

test('Modelo · contenido selectivo y privacidad', () => {
  if (!isDeepStrictEqual(restriccionesContenido({include:['guía'], exclude:['secreto']}, 'guía'), [])) throw new Error('Contexto manual válido')
  if (!isDeepStrictEqual(restriccionesContenido({include:['guía'], exclude:['secreto']}, 'secreto'), ['Falta contenido: guía', 'Se filtró contenido: secreto'])) throw new Error('Contexto manual inválido')
})

test('Modelo · dominios, etapas e historia del trabajo', () => {
  const input = {installed:['finance'], expected:['finance'], step:'brief', status:'In Progress', steps:[{id:'brief'}], creation:true}
  if (!isDeepStrictEqual(restriccionesTrabajo(input, {domains:['finance'], step:'brief', status:'In Progress', steps:[{id:'brief'}], history:[{action:'create', result:'ok', domains:['finance']}]}), [])) throw new Error('Trabajo manual válido')
  if (!isDeepStrictEqual(restriccionesTrabajo(input, {domains:['finance'], step:'otra', status:'Todo', steps:[], history:[]}), ['Se perdió la etapa actual', 'Se perdió el estado actual', 'No se usaron las etapas del dominio', 'Falta la selección en la historia'])) throw new Error('Trabajo manual inválido')
})

function snapshot(path) {
  const stat = lstatSync(path, {throwIfNoEntry:false})
  if (!stat) return null
  if (stat.isSymbolicLink()) return {link:readlinkSync(path)}
  if (stat.isDirectory()) return Object.fromEntries(readdirSync(path).sort().map(name => [name, snapshot(join(path, name))]))
  return readFileSync(path, 'base64')
}

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), 'fh-domains-'))
  t.after(() => rmSync(dir, {recursive:true, force:true}))
  const home = join(dir, 'user'), privateHome = join(dir, 'private'), cwd = join(dir, 'project')
  mkdirSync(home); mkdirSync(cwd)
  const env = {...process.env, HOME:home, FH_HOME:privateHome, NODE_OPTIONS:'',
    XDG_CONFIG_HOME:join(home, '.config'), XDG_DATA_HOME:join(home, '.local/share'),
    XDG_CACHE_HOME:join(home, '.cache'), PATH:join(home, '.local/bin')}
  const raw = (args, data = {}, folder = cwd) => {
    const result = spawnSync(process.execPath, [cli, ...args], {env, cwd:folder,
      input:JSON.stringify(data), encoding:'utf8', timeout:5000})
    assert.equal(result.error, undefined, result.error?.message)
    return result
  }
  const run = (args, data, folder) => {
    const result = raw(args, data, folder)
    assert.equal(result.status, 0, `${args.join(' ')}: ${result.stderr || result.stdout}`)
    return JSON.parse(result.stdout)
  }
  run(['setup', '--json'], profile)
  const install = (ids = available) => ids.forEach(id => run(['domain', 'init'], {id}))
  const create = (work, domains, extra = {}, folder) => run(['execute'],
    {action:'create', work, title:'Encargo de prueba', domains, ...extra}, folder)
  return {dir, home:privateHome, cwd, raw, run, install, create}
}

test('El perfil software ofrece las cuatro plantillas sin instalar ninguna', t => {
  const f = fixture(t)
  const list = f.run(['domain', 'list'])
  assert.deepEqual(restriccionesCatalogo({available, installed:[]}, list), [])
  assert.deepEqual(list.installed, [])
})

test('El plan de un dominio no escribe y la instalación solo crea su plantilla', t => {
  const f = fixture(t), before = snapshot(f.dir)
  f.run(['domain', 'init', '--plan'], {id:'finance'})
  assert.deepEqual(restriccionesConservacion(before, snapshot(f.dir)), [])
  f.install(['finance'])
  assert.deepEqual(readdirSync(join(f.home, 'domains')), ['finance'])
  for (const path of ['domain.json', 'GUIDE.md', 'brain/MEMORY.md']) {
    const content = readFileSync(join(f.home, 'domains/finance', path), 'utf8')
    assert.ok(content.trim(), `La plantilla debe incluir ${path}`)
    if (path === 'domain.json') assert.equal(JSON.parse(content).id, 'finance')
  }
  assert.deepEqual(f.run(['domain', 'list']).installed, ['finance'])
})

test('Reinstalar un dominio conserva la guía y la memoria editadas localmente', t => {
  const f = fixture(t)
  f.install(['finance'])
  const domain = join(f.home, 'domains/finance')
  writeFileSync(join(domain, 'GUIDE.md'), '# Guía financiera local\n')
  writeFileSync(join(domain, 'brain/MEMORY.md'), '# Recuerdos privados\n')
  const before = snapshot(domain)
  f.install(['finance'])
  assert.deepEqual(restriccionesConservacion(before, snapshot(domain)), [])
})

test('La clínica, las noticias y los bordes léxicos seleccionan dominios completos sin tildes ni distinción de mayúsculas', t => {
  const f = fixture(t)
  f.install()
  // 200 variantes reproducibles; esperados literales de la tabla, sin tokenizar en el modelo.
  let seed = 19
  for (let i = 0; i < 200; i++) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0
    const entry = cases[i % cases.length]
    let prompt = seed & 1 ? entry.prompt.toUpperCase() : entry.prompt
    if (seed & 2) prompt = prompt.normalize('NFD').replace(/\p{M}/gu, '')
    if (seed & 4) prompt = `¿${prompt}?`
    const real = f.run(['route'], {prompt})
    assert.deepEqual(restriccionesDominios({installed:available, expected:entry.expected}, real), [], prompt)
    assert.deepEqual(sorted(real.domains), sorted(entry.expected), prompt)
  }
})

test('Las señales no activan dominios ausentes, incluso con cero instalados', t => {
  const f = fixture(t)
  assert.deepEqual(restriccionesDominios({installed:[], expected:[]}, f.run(['route'], {prompt:mixed})), [])
  f.install(['finance'])
  assert.deepEqual(restriccionesDominios({installed:['finance'], expected:['finance']}, f.run(['route'], {prompt:mixed})), [])
  assert.deepEqual(f.run(['route'], {prompt:'Noticias de IA'}), {domains:[]})
})

test('La selección explícita manda sobre el texto, incluida una lista vacía', t => {
  const f = fixture(t)
  f.install()
  for (const domains of [[], ['ai-research'], ['finance', 'software']]) {
    const output = f.run(['route'], {prompt:mixed, domains})
    assert.deepEqual(restriccionesDominios({installed:available, expected:domains}, output), [])
  }
})

test('Una elección explícita sin instalar o insegura se rechaza tanto al enrutar como al crear', t => {
  const f = fixture(t)
  f.install(['finance'])
  for (const domains of [['software'], ['desconocido'], ['../finance']]) {
    assert.deepEqual(restriccionesRechazo(f.raw(['route'], {prompt:mixed, domains})), [])
    const work = `INVALID-${domains[0].length}`
    assert.deepEqual(restriccionesRechazo(f.raw(['execute'], {action:'create', work, title:'Inválido', domains})), [])
    assert.deepEqual(f.run(['query'], {work}).actions, ['create'])
  }
})

test('Los dominios elegidos sobreviven a create, query e historia de creación entre procesos', t => {
  const f = fixture(t), domains = ['finance', 'clinical-operations']
  f.install(domains)
  const created = f.create('DOM-1', domains)
  assert.deepEqual(restriccionesTrabajo({installed:domains, expected:domains, creation:true}, f.run(['query'], {work:'DOM-1'})), [])
  assert.deepEqual(sorted(created.domains), sorted(domains))
  const queried = f.run(['query'], {work:'DOM-1'})
  assert.deepEqual(sorted(queried.domains), sorted(domains))
  assert.deepEqual(sorted(queried.history.find(event => event.action === 'create' && event.result === 'ok').domains), sorted(domains))
  assert.deepEqual(sorted(f.run(['query']).find(job => job.work === 'DOM-1').domains), sorted(domains))
})

test('El caso G incorpora software si está instalado y no lo inventa cuando está ausente', t => {
  for (const installed of [[], ['software']]) {
    const f = fixture(t)
    f.install(installed)
    f.create('DOM-G', undefined, {code:'G'})
    const job = f.run(['query'], {work:'DOM-G'})
    assert.deepEqual(restriccionesDominios({installed, expected:installed}, job), [])
  }
})

test('Crear Animación admite plan sin escrituras, instala solo datos privados y reconoce su frase completa', t => {
  const f = fixture(t)
  const input = {id:'animation', title:'Animación', keywords:['animación 3D'], guide:'# Guía de animación local'}
  const before = snapshot(f.dir)
  f.run(['domain', 'create', '--plan'], input)
  assert.deepEqual(restriccionesConservacion(before, snapshot(f.dir)), [])
  f.run(['domain', 'create'], input)
  const domain = join(f.home, 'domains/animation')
  const manifest = JSON.parse(readFileSync(join(domain, 'domain.json'), 'utf8'))
  assert.equal(manifest.id, 'animation')
  assert.equal(manifest.title, 'Animación')
  assert.deepEqual(manifest.keywords, ['animación 3D'])
  assert.equal(readFileSync(join(domain, 'GUIDE.md'), 'utf8').trim(), input.guide)
  assert.ok(readFileSync(join(domain, 'brain/MEMORY.md'), 'utf8').trim())
  assert.deepEqual(readdirSync(join(f.home, 'domains')), ['animation'])
  assert.deepEqual(readdirSync(f.cwd), [], 'Los datos del dominio quedan fuera del proyecto')
  assert.deepEqual(f.run(['domain', 'list']).installed, ['animation'])
  for (const prompt of ['Hagamos ANIMACION 3D', 'animación 3D']) {
    assert.deepEqual(restriccionesDominios({installed:['animation'], expected:['animation']}, f.run(['route'], {prompt})), [])
  }
  assert.deepEqual(restriccionesDominios({installed:['animation'], expected:[]}, f.run(['route'], {prompt:'preanimación 3Des'})), [])
})

test('Crear sin domains detecta los dominios del título y conserva la selección en la historia', t => {
  const f = fixture(t)
  f.install()
  f.create('DOM-TITLE', undefined, {title:mixed})
  assert.deepEqual(restriccionesTrabajo({installed:available, expected:['software', 'clinical-operations', 'finance'], creation:true},
    f.run(['query'], {work:'DOM-TITLE'})), [])
})

test('Elegir solo finance sin workflow ni code usa las etapas de su plantilla', t => {
  const f = fixture(t)
  f.install(['finance'])
  const {steps} = JSON.parse(readFileSync(join(f.home, 'domains/finance/domain.json'), 'utf8'))
  f.create('DOM-FINANCE', ['finance'])
  assert.deepEqual(restriccionesTrabajo({installed:['finance'], expected:['finance'], steps, creation:true},
    f.run(['query'], {work:'DOM-FINANCE'})), [])
  assert.ok(Array.isArray(steps) && steps.length, 'La plantilla financiera debe definir etapas propias')
  assert.notDeepEqual(steps, profile.steps, 'Debe distinguirse de las etapas del perfil software')
  f.run(['execute'], {work:'DOM-FINANCE', action:'start'})
  assert.deepEqual(restriccionesTrabajo({installed:['finance'], expected:['finance'], steps, step:steps[0].id, status:'In Progress'},
    f.run(['query'], {work:'DOM-FINANCE'})), [])
})

test('Cambiar dominios en Brief mantiene etapa, estado e historia anterior y registra la nueva selección', t => {
  const f = fixture(t)
  f.install(['software'])
  f.create('DOM-CHANGE', [])
  f.run(['execute'], {work:'DOM-CHANGE', action:'start'})
  const before = f.run(['query'], {work:'DOM-CHANGE'})
  f.run(['execute'], {work:'DOM-CHANGE', step:'brief', action:'domains', domains:['software']})
  assert.deepEqual(restriccionesTrabajo({installed:['software'], expected:['software'], step:'brief', status:'In Progress', steps:before.steps, change:true},
    f.run(['query'], {work:'DOM-CHANGE'})), [])
  const after = f.run(['query'], {work:'DOM-CHANGE'})
  assert.deepEqual(after.history.slice(0, before.history.length), before.history)
  assert.equal(after.history.at(-1).action, 'domains')
})

test('El contexto entrega solo guías seleccionadas y nunca memorias ni notas privadas', t => {
  const f = fixture(t)
  f.install()
  for (const id of available) {
    const domain = join(f.home, 'domains', id)
    writeFileSync(join(domain, 'GUIDE.md'), `GUIA-${id}-PUBLICA`)
    writeFileSync(join(domain, 'brain/MEMORY.md'), `MEMORIA-${id}-PRIVADA`)
    writeFileSync(join(domain, 'brain/nota.md'), `NOTA-${id}-PRIVADA`)
  }
  writeFileSync(join(f.home, 'brain/MEMORY.md'), 'MEMORIA-GLOBAL-PRIVADA')
  f.create('DOM-CTX', ['finance', 'clinical-operations'])
  const output = JSON.stringify(f.run(['context'], {work:'DOM-CTX'}))
  assert.deepEqual(restriccionesContenido({include:['GUIA-finance-PUBLICA', 'GUIA-clinical-operations-PUBLICA'], exclude:['GUIA-software-PUBLICA', 'GUIA-ai-research-PUBLICA', 'MEMORIA-', 'NOTA-']}, f.run(['context'], {work:'DOM-CTX'})), [])
  for (const id of ['software', 'ai-research']) assert.ok(!output.includes(`GUIA-${id}-PUBLICA`))
  assert.doesNotMatch(output, /MEMORIA-|NOTA-/)
  f.create('DOM-EMPTY', [])
  assert.doesNotMatch(JSON.stringify(f.run(['context'], {work:'DOM-EMPTY'})), /GUIA-|MEMORIA-|NOTA-/)
})

test('El hook sugiere dominios sin trabajo y muestra los del encargo solo dentro de su carpeta, igual en Codex', t => {
  const f = fixture(t)
  f.install()
  for (const id of available) writeFileSync(join(f.home, 'domains', id, 'GUIDE.md'), `GUIA-SECRETA-${id}`)
  const prompt = mixed + ' MARCADOR-PRIVADO-DEL-PROMPT'
  const hook = cwd => {
    const claude = f.raw(['hook'], {cwd, prompt})
    assert.equal(claude.status, 0)
    const codex = f.run(['hook', '--codex'], {cwd, prompt}).hookSpecificOutput
    assert.equal(codex.hookEventName, 'UserPromptSubmit')
    assert.equal(codex.additionalContext.trim(), claude.stdout.trim())
    assert.doesNotMatch(claude.stdout, /GUIA-SECRETA-|MARCADOR-PRIVADO-DEL-PROMPT/)
    assert.ok(!claude.stdout.includes(mixed), 'No debe repetir el prompt')
    return claude.stdout
  }
  const suggestion = hook(f.cwd)
  assert.deepEqual(restriccionesContenido({include:['software', 'clinical-operations', 'finance'], exclude:['ai-research', mixed, 'GUIA-SECRETA-', 'MARCADOR-PRIVADO-DEL-PROMPT']}, hook(f.cwd)), [])
  assert.ok(!suggestion.includes('ai-research'))
  const neighbor = join(f.dir, 'project2'), child = join(f.cwd, 'child')
  mkdirSync(neighbor); mkdirSync(child)
  f.create('DOM-HOOK', ['ai-research'])
  for (const cwd of [f.cwd, child]) {
    const text = hook(cwd)
    assert.match(text, /DOM-HOOK/)
    assert.match(text, /ai-research/)
  }
  assert.doesNotMatch(hook(neighbor), /DOM-HOOK|ai-research/)
})

test('Un ID de dominio inseguro o inexistente se rechaza sin escribir, también en plan', t => {
  const f = fixture(t)
  for (const id of ['../escape', '/tmp/escape', 'finance/../../escape', '..', 'finance\\escape', 'desconocido']) {
    for (const args of [['domain', 'init'], ['domain', 'init', '--plan']]) {
      const before = snapshot(f.dir)
      assert.deepEqual(restriccionesRechazo(f.raw(args, {id})), [])
      assert.deepEqual(restriccionesConservacion(before, snapshot(f.dir)), [])
    }
  }
})

for (const part of ['domains', 'domains/finance', 'domains/finance/domain.json', 'domains/finance/GUIDE.md', 'domains/finance/brain', 'domains/finance/brain/MEMORY.md']) {
  test(`La instalación rechaza el enlace simbólico ${part} sin alterar su destino`, t => {
    const f = fixture(t), target = join(f.dir, 'ajeno'), link = join(f.home, part)
    const directory = ['domains', 'domains/finance', 'domains/finance/brain'].includes(part)
    if (directory) mkdirSync(target)
    else writeFileSync(target, 'Contenido ajeno que no debe cambiar')
    mkdirSync(dirname(link), {recursive:true})
    symlinkSync(target, link)
    const before = snapshot(f.dir)
    assert.deepEqual(restriccionesRechazo(f.raw(['domain', 'init'], {id:'finance'})), [])
    assert.deepEqual(restriccionesConservacion(before, snapshot(f.dir)), [])
  })
}

test('El contexto rechaza una guía enlazada sin revelar el archivo ajeno', t => {
  const f = fixture(t)
  f.install(['finance'])
  f.create('DOM-LINK', ['finance'])
  const target = join(f.dir, 'privado.md'), guide = join(f.home, 'domains/finance/GUIDE.md')
  writeFileSync(target, 'SECRETO-AJENO')
  rmSync(guide)
  symlinkSync(target, guide)
  const before = snapshot(f.dir)
  assert.deepEqual(restriccionesRechazo(f.raw(['context'], {work:'DOM-LINK'})), [])
  assert.doesNotMatch(f.raw(['context'], {work:'DOM-LINK'}).stdout, /SECRETO-AJENO/)
  assert.deepEqual(restriccionesConservacion(before, snapshot(f.dir)), [])
})
