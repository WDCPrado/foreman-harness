import test from 'node:test'
import assert from 'node:assert/strict'
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, existsSync, rmSync, readdirSync, lstatSync, readlinkSync, symlinkSync, realpathSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { spawnSync } from 'node:child_process'

const cli = fileURLToPath(new URL('../bin/fh.mjs', import.meta.url))
const profile = {
  name: 'Sol', occupation: 'Diseñadora', description: 'Diseño identidad para pequeños negocios',
  kind: 'design', tools: ['Figma'], steps: [{ label: 'Bocetar', tools: ['Figma'] }],
  deliverables: 'Identidad y artes finales', clients: ['codex', 'claude'], obsidian: 'none',
}
const ids = ['runtime', 'command', 'profile', 'brain', 'clients', 'obsidian']
const statuses = ['ok', 'skipped', 'failed', 'warning']

function snapshot(path) {
  const stat = lstatSync(path, { throwIfNoEntry: false })
  if (!stat) return null
  if (stat.isSymbolicLink()) return { link: readlinkSync(path) }
  if (stat.isDirectory()) return Object.fromEntries(readdirSync(path).sort().map(name => [name, snapshot(join(path, name))]))
  return { content: readFileSync(path).toString('base64'), mode: stat.mode & 0o777 }
}

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), 'fh-setup-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  const home = join(dir, 'user'), privateHome = join(dir, 'private'), cwd = join(dir, 'project')
  mkdirSync(home)
  mkdirSync(cwd)
  const guard = join(dir, 'guard.cjs'), trace = join(dir, 'external-calls.log')
  // No prueba de setup puede descargar nada ni ejecutar un instalador real.
  writeFileSync(guard, `
const fs = require('node:fs');
const deny = kind => (...args) => {
  fs.appendFileSync(process.env.FH_TEST_TRACE, kind + '\\n');
  throw Error('La prueba bloqueó una operación externa: ' + kind);
};
for (const module of ['node:http', 'node:https']) {
  const api = require(module);
  api.request = deny(module); api.get = deny(module);
}
const net = require('node:net');
net.connect = deny('net'); net.createConnection = deny('net');
net.Socket.prototype.connect = deny('socket');
globalThis.fetch = deny('fetch');
const child = require('node:child_process');
for (const method of ['exec', 'execSync', 'execFile', 'execFileSync', 'spawn', 'spawnSync', 'fork']) child[method] = deny(method);
require('node:module').syncBuiltinESMExports();
`)
  const env = {
    ...process.env, HOME: home, FH_HOME: privateHome,
    XDG_CONFIG_HOME: join(home, '.config'), XDG_DATA_HOME: join(home, '.local/share'),
    XDG_CACHE_HOME: join(home, '.cache'), NODE_OPTIONS: '', FH_TEST_TRACE: trace,
    PATH: join(home, '.local/bin'),
  }
  const command = (args, input = '') => {
    const result = spawnSync(process.execPath, ['--require', guard, cli, ...args], {
      cwd, env, input, encoding: 'utf8', timeout: 5000,
    })
    assert.equal(result.error, undefined, result.error?.message)
    return result
  }
  const run = (args, data) => command(args, data === undefined ? '' : JSON.stringify(data))
  const success = result => {
    assert.equal(result.status, 0, result.stderr || result.stdout)
    return JSON.parse(result.stdout)
  }
  const noExternalCalls = () => assert.equal(existsSync(trace), false, 'No debe llamar a red ni a procesos instaladores')
  return { dir, home, privateHome, env, run, command, success, noExternalCalls }
}

function checks(result) {
  assert.ok(Array.isArray(result.checks), 'Debe informar las comprobaciones de instalación')
  for (const id of ids) {
    const check = result.checks.find(item => item.id === id)
    assert.ok(check, `Falta la comprobación ${id}`)
    assert.ok(statuses.includes(check.status), `Estado inválido para ${id}: ${check.status}`)
  }
  return Object.fromEntries(result.checks.map(check => [check.id, check.status]))
}

function rejected(result) {
  assert.equal(result.status, 1, 'La operación debe informar que falló')
  const output = JSON.parse(result.stdout.trim() || result.stderr.trim())
  assert.ok(typeof output.error === 'string' || output.checks?.some(check => check.status === 'failed'), 'El error debe venir del CLI y describir el problema')
  return output
}

test('Dado un perfil de diseño, cuando se consulta el plan, entonces informa lo pendiente sin escribir ni instalar (bordes: Obsidian omitido, none, existing e install)', t => {
  const observations = [undefined, 'none', 'existing', 'install'].map(obsidian => {
    const f = fixture(t)
    const input = { ...profile }
    if (obsidian === undefined) delete input.obsidian
    else input.obsidian = obsidian
    const before = snapshot(f.dir)
    const result = f.run(['setup', '--plan', '--json'], input)
    return { f, before, after: snapshot(f.dir), result, obsidian }
  })
  for (const { f, before, after, result, obsidian } of observations) {
    assert.deepEqual(after, before, `El plan de ${obsidian ?? 'default'} debe ser de solo lectura`)
    const output = f.success(result)
    assert.ok(Array.isArray(output.plan))
    for (const id of ids) {
      const step = output.plan.find(item => item.id === id)
      assert.ok(step, `Falta ${id} en el plan`)
      assert.ok([...statuses, 'pending'].includes(step.status))
    }
    assert.equal(output.plan.find(item => item.id === 'profile').status, 'pending')
    f.noExternalCalls()
  }
})

test('Dado un perfil de diseño confirmado, cuando se configura Foreman, entonces quedan comando, perfil, brain navegable y clientes listos para trabajar', t => {
  const f = fixture(t)
  const output = f.success(f.run(['setup', '--json'], profile))
  const command = join(f.home, '.local/bin/fh')
  assert.ok(lstatSync(command, { throwIfNoEntry: false })?.isSymbolicLink(), 'setup debe enlazar el comando')
  assert.equal(realpathSync(command), realpathSync(cli))
  assert.equal(JSON.parse(readFileSync(join(f.privateHome, 'profile.json'), 'utf8')).name, profile.name)
  const brain = join(f.privateHome, 'brain')
  for (const folder of ['contextos', 'proyectos', 'decisiones', 'tecnicas', 'forma-de-trabajo']) {
    assert.ok(lstatSync(join(brain, folder), { throwIfNoEntry: false })?.isDirectory(), `Falta la carpeta ${folder}`)
  }
  const links = [...readFileSync(join(brain, 'MEMORY.md'), 'utf8').matchAll(/\[\[([^\]|#]+)(?:[^\]]*)\]\]/g)]
  assert.ok(links.length > 0, 'MEMORY.md debe conducir a notas mediante wikilinks')
  for (const [, destination] of links) {
    const note = destination.endsWith('.md') ? destination : destination + '.md'
    assert.ok(existsSync(join(brain, note)), `El wikilink ${destination} debe apuntar a una nota real`)
  }
  for (const client of profile.clients) {
    assert.equal(realpathSync(join(f.home, `.${client}/skills/foreman`)), realpathSync(join(f.privateHome, 'skills/foreman')))
  }
  const setupChecks = checks(output)
  const doctorChecks = checks(f.success(f.run(['doctor', '--json'])))
  for (const id of ids.filter(id => id !== 'obsidian')) {
    assert.equal(setupChecks[id], 'ok', id)
    assert.equal(doctorChecks[id], 'ok', id)
  }
  assert.equal(doctorChecks.obsidian, 'skipped')
  f.noExternalCalls()
})

test('Dado un perfil existente y un enlace de comando perdido, cuando se ejecuta setup sin respuestas, entonces lo repara sin volver a entrevistar ni cambiar el perfil', t => {
  const f = fixture(t)
  f.success(f.run(['setup', '--json'], profile))
  const saved = readFileSync(join(f.privateHome, 'profile.json'), 'utf8')
  const command = join(f.home, '.local/bin/fh')
  rmSync(command, { force: true })
  const output = f.success(f.run(['setup']))
  assert.equal(realpathSync(command), realpathSync(cli))
  assert.equal(readFileSync(join(f.privateHome, 'profile.json'), 'utf8'), saved)
  assert.equal(checks(output).command, 'ok')
  f.noExternalCalls()
})

test('Dado un perfil y notas personales guardadas, cuando se reintenta el mismo JSON, entonces setup termina bien y conserva las notas y el perfil', t => {
  const f = fixture(t)
  f.success(f.run(['setup', '--json'], profile))
  const memory = join(f.privateHome, 'brain/MEMORY.md')
  writeFileSync(memory, readFileSync(memory, 'utf8') + '\n- No cambiar mi paleta de marca.\n- [[nota-personal]]\n')
  const note = join(f.privateHome, 'brain/nota-personal.md')
  writeFileSync(note, '# Mi nota\nContenido irremplazable.\n')
  const before = snapshot(join(f.privateHome, 'brain'))
  const saved = readFileSync(join(f.privateHome, 'profile.json'), 'utf8')
  const output = f.success(f.run(['setup', '--json'], profile))
  assert.deepEqual(snapshot(join(f.privateHome, 'brain')), before)
  assert.equal(readFileSync(join(f.privateHome, 'profile.json'), 'utf8'), saved)
  assert.equal(checks(output).brain, 'ok')
  f.noExternalCalls()
})

test('Dado un fh ajeno en la carpeta de comandos, cuando se configura Foreman, entonces se informa el conflicto y se conserva esa entrada (bordes: archivo y enlace)', t => {
  for (const kind of ['file', 'link']) {
    const f = fixture(t)
    const command = join(f.home, '.local/bin/fh')
    mkdirSync(dirname(command), { recursive: true })
    const foreign = join(f.dir, 'otra-herramienta')
    writeFileSync(foreign, 'herramienta ajena')
    if (kind === 'file') writeFileSync(command, 'mi fh')
    else symlinkSync(foreign, command)
    const before = snapshot(command)
    const result = f.run(['setup', '--json'], profile)
    rejected(result)
    assert.deepEqual(snapshot(command), before)
    assert.equal(readFileSync(foreign, 'utf8'), 'herramienta ajena')
    f.noExternalCalls()
  }
})

test('Dado un perfil enlazado a otro archivo, cuando se intenta configurar Foreman, entonces se rechaza sin pisar el destino ni instalar (borde: destino existente o ausente)', t => {
  for (const present of [true, false]) {
    const f = fixture(t)
    mkdirSync(f.privateHome, { mode: 0o700 })
    const foreign = join(f.dir, 'perfil-ajeno.json')
    if (present) writeFileSync(foreign, JSON.stringify(profile))
    symlinkSync(foreign, join(f.privateHome, 'profile.json'))
    const before = snapshot(f.dir)
    const result = f.run(['setup', '--json'], profile)
    rejected(result)
    assert.deepEqual(snapshot(f.dir), before)
    f.noExternalCalls()
  }
})

test('Dado un cliente cuyo enlace desapareció, cuando doctor revisa la instalación y setup se repite, entonces doctor informa el fallo y setup lo repara', t => {
  const f = fixture(t)
  f.success(f.run(['setup', '--json'], profile))
  const link = join(f.home, '.codex/skills/foreman')
  rmSync(link, { force: true })
  const before = snapshot(f.dir)
  const broken = f.run(['doctor', '--json'])
  assert.equal(broken.status, 1)
  assert.equal(checks(JSON.parse(broken.stdout)).clients, 'failed')
  assert.deepEqual(snapshot(f.dir), before, 'doctor solo informa el problema')
  assert.equal(checks(f.success(f.run(['setup']))).clients, 'ok')
  assert.equal(realpathSync(link), realpathSync(join(f.privateHome, 'skills/foreman')))
  assert.equal(checks(f.success(f.run(['doctor', '--json']))).clients, 'ok')
  f.noExternalCalls()
})

test('Dado que no se pidió Obsidian, cuando se configura Foreman, entonces lo omite sin instalar ni crear configuración (bordes: elección omitida y none)', t => {
  for (const explicit of [false, true]) {
    const f = fixture(t)
    const input = { ...profile }
    if (!explicit) delete input.obsidian
    const output = f.success(f.run(['setup', '--json'], input))
    assert.equal(existsSync(join(f.home, '.config/obsidian')), false)
    assert.equal(existsSync(join(f.privateHome, 'brain/.obsidian')), false)
    f.noExternalCalls()
    assert.equal(checks(output).obsidian, 'skipped')
  }
})

test('Dado un perfil inválido, cuando se pide setup, entonces falla antes de instalar o escribir datos (bordes: JSON roto, array, null, perfil incompleto y Obsidian desconocido)', t => {
  const invalid = ['{', '[]', 'null', JSON.stringify({ ...profile, name: '', obsidian: 'install' }), JSON.stringify({ ...profile, obsidian: 'automatic' })]
  const observations = invalid.map(input => {
    const f = fixture(t)
    const before = snapshot(f.dir)
    const result = f.command(['setup', '--json'], input)
    return { f, before, after: snapshot(f.dir), result }
  })
  for (const { f, before, after, result } of observations) {
    rejected(result)
    assert.deepEqual(after, before, 'Validar la entrada precede a cualquier efecto de instalación')
    f.noExternalCalls()
  }
})

test('la entrevista por chat es de solo lectura y el registro local solo guarda fecha, paso y estado', t => {
  const f = fixture(t)
  const before = snapshot(f.dir)
  assert.equal(f.success(f.run(['setup','--next'], {answers:[]})).field,'name')
  const result = f.success(f.run(['setup','--next'], {answers:['Sol','Diseño','Marcas','Figma','SVG','diseño','Bocetar','Figma','','','','none','codex,claude']}))
  assert.equal(result.ready,true)
  assert.deepEqual(snapshot(f.dir),before)
  f.success(f.run(['setup','--json'], result.profile))
  const log = join(f.privateHome,'setup.jsonl')
  assert.equal(lstatSync(log).mode & 0o777,0o600)
  const events = readFileSync(log,'utf8').trim().split('\n').map(line=>JSON.parse(line))
  assert.deepEqual(events.map(event=>event.id).sort(),[...ids].sort())
  for (const event of events) assert.deepEqual(Object.keys(event).sort(),['date','id','status'])
  f.noExternalCalls()
})

test('un borrador sin enlace queda intacto y se informa al revisar la memoria sin bloquear la reparación', t => {
  const f = fixture(t)
  f.success(f.run(['setup','--json'],profile))
  const orphan = join(f.privateHome,'brain/borrador.md')
  writeFileSync(orphan,'Trabajo pendiente')
  f.success(f.run(['setup','--json'],profile))
  assert.equal(readFileSync(orphan,'utf8'),'Trabajo pendiente')
  assert.equal(f.run(['brain','check']).status,1)
  assert.equal(checks(f.success(f.run(['doctor']))).brain,'warning')
})

test('un modo contradictorio y un parámetro mal escrito no autorizan a instalar', t => {
  const f = fixture(t)
  const before = snapshot(f.dir)
  rejected(f.run(['setup','--json','--obsidian','install'],profile))
  rejected(f.run(['setup','--pla','--json'],profile))
  assert.deepEqual(snapshot(f.dir),before)
  f.noExternalCalls()
})

test('una skill local editada se conserva y se informa el conflicto en plan y diagnóstico', t => {
  const f = fixture(t)
  f.success(f.run(['setup','--json'],profile))
  const skill = join(f.privateHome,'skills/foreman/SKILL.md')
  writeFileSync(skill,'contenido local')
  assert.equal(f.run(['setup','--plan']).status,1)
  assert.equal(checks(rejected(f.run(['doctor']))).clients,'failed')
  rejected(f.run(['setup']))
  assert.equal(readFileSync(skill,'utf8'),'contenido local')
})

test('si desaparece el brain, doctor falla y setup restaura los índices', t => {
  const f = fixture(t)
  f.success(f.run(['setup','--json'],profile))
  rmSync(join(f.privateHome,'brain'),{recursive:true})
  assert.equal(checks(rejected(f.run(['doctor']))).brain,'failed')
  assert.equal(checks(f.success(f.run(['setup']))).brain,'ok')
  const saved = f.success(f.run(['remember'],{note:'Aprobado',section:'decisiones',title:'Cartel'}))
  assert.ok(readFileSync(saved.file,'utf8').includes('Aprobado'))
  assert.equal(f.success(f.run(['brain','check'])).ok,true)
})

test('se puede conectar una bóveda ya registrada y volver a Markdown sin cambiar el registro', t => {
  const f = fixture(t)
  f.success(f.run(['setup','--json'],profile))
  const executable = join(f.home,'.local/bin/obsidian')
  writeFileSync(executable,'',{mode:0o700})
  const config = join(f.home,'.config/obsidian/obsidian.json')
  mkdirSync(dirname(config),{recursive:true})
  writeFileSync(config,JSON.stringify({vaults:{inicial:{path:join(f.privateHome,'brain')}}}))
  const before = snapshot(config)
  const active = f.success(f.run(['setup','--obsidian','existing']))
  assert.equal(checks(active).obsidian,'ok')
  assert.equal(f.success(f.run(['profile'])).obsidian,'existing')
  assert.equal(checks(f.success(f.run(['doctor']))).obsidian,'ok')
  assert.equal(checks(f.success(f.run(['setup','--obsidian','none']))).obsidian,'skipped')
  assert.deepEqual(snapshot(config),before)
  f.noExternalCalls()
})
