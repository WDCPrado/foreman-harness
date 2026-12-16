import { fileURLToPath } from 'node:url'
import { spawnSync } from 'node:child_process'
import { resolve, sep } from 'node:path'
import { realpathSync, readFileSync, lstatSync, readlinkSync, existsSync } from 'node:fs'
import { createHash } from 'node:crypto'

const definitions = [
  ['G', 'research', 'Investigación', []],
  ['ABCDEF', 'workspace', 'Rama y entorno local', ['Git']],
  ['CF', 'contract', 'Contrato', []],
  ['BCF', 'red', 'Pruebas que reproducen el caso', ['Node']],
  ['ABCDEF', 'implement', 'Implementación', []],
  ['BCF', 'tests', 'Pruebas de lo cambiado', ['Node']],
  ['ABCDEF', 'review', 'Revisión independiente', []],
  ['ABCDEF', 'pr', 'Seguimiento del PR', ['GitHub']]
]
export function stages(code) {
  if (typeof code !== 'string' || !/^[A-G]$/.test(code)) throw Error('Elige un caso entre A y G')
  return definitions.filter(([cases]) => cases.includes(code)).map(([,id,label,tools]) => ({id,label,tools}))
}

export function linearPlan({team,project}, input) {
  if (!team || !project) throw Error('Faltan equipo y proyecto en linear.json')
  if (input.action === 'start' && /^[A-Z][A-Z0-9]*-\d+$/.test(input.work)) {
    if (!['Todo','Backlog'].includes(input.card?.status)) throw Error('Relee la tarjeta pendiente antes de iniciar')
    verifyReceipt({team,project},input.work,input.card.status,input.card)
    return {id:input.work,state:'In Progress'}
  }
  const {title,description,criteria,type} = input
  if (input.action !== 'create' || !Array.isArray(criteria) || criteria.length < 2 || criteria.length > 5 ||
    ![title,description,type,...criteria].every(s => typeof s === 'string' && s.trim()))
    throw Error('Se requiere título, descripción, tipo y entre 2 y 5 criterios')
  return {team,project,title,assignee:'me',state:'Todo',labels:['Claude Code',type],
    description:description + '\n\n## Listo cuando\n\n' + criteria.map(c => '- [ ] '+c).join('\n')}
}

export function verifyReceipt({team,project}, work, state, card) {
  if (!team || !project || card?.id !== work || card.status !== state || card.team !== team || card.project !== project)
    throw Error('La lectura de Linear no coincide con la tarjeta, proyecto, equipo o estado esperado')
}

function run(cwd, command, args) {
  const env = {...process.env}
  delete env.NODE_TEST_CONTEXT
  const result = spawnSync(command,args,{cwd,env,encoding:'utf8',timeout:120000,maxBuffer:16*1024*1024})
  if (result.error || result.status == null) throw Error('No se pudo ejecutar '+command)
  return result
}

export function testRun(cwd, files) {
  if (!Array.isArray(files) || !files.length) throw Error('Indica los archivos de prueba')
  const paths = files.map(file => {
    const path = realpathSync(resolve(cwd,file))
    if (!path.startsWith(realpathSync(cwd)+sep) || !/\.test\.[cm]?[jt]s$/.test(path)) throw Error('Prueba fuera del proyecto o sin sufijo .test')
    return path
  })
  const reporter = fileURLToPath(new URL('./reporter.mjs',import.meta.url))
  const {status,stdout} = run(cwd,process.execPath,['--test','--test-isolation=none','--test-reporter='+reporter,...paths])
  const summary = stdout.trimEnd().split('\n').at(-1)
  if (!summary.startsWith('FH_RESULT ')) throw Error('No se pudo leer el resultado de node:test')
  const {passed,failed,cancelled,skipped,todo,assertions,empty} = JSON.parse(summary.slice(10))
  if (empty || !(passed+failed > 0) || cancelled || skipped || todo ||
    (failed === 0 ? status !== 0 : status !== 1 || assertions !== failed))
    throw Error('Resultado no concluyente. Comprueba el arranque, las omisiones y los errores de las pruebas')
  return {passed,failed,exitCode:status,paths}
}

function git(cwd,...args) {
  const result = run(cwd,'git',args)
  if (result.status) throw Error('Falló git '+args[0])
  return result.stdout.trimEnd()
}

export function workspace(work,base) {
  const cwd = git(process.cwd(),'rev-parse','--show-toplevel')
  const branch = git(cwd,'branch','--show-current')
  if (branch.split('/').at(-1) !== work.toLowerCase() || !branch.includes('/')) throw Error('La rama debe llevar el ID del trabajo')
  if (!/^[a-zA-Z0-9][a-zA-Z0-9._/-]*$/.test(base)) throw Error('Base inválida')
  const remote = run(cwd,'git',['remote','get-url','origin']).stdout.trim()
  const slug = remote.match(/github\.com[:/]([\w.-]+\/[\w.-]+?)(?:\.git)?\/?$/)?.[1]
  return {cwd,branch,base,origin:git(cwd,'merge-base','HEAD','origin/'+base),...(slug && {slug})}
}

// La huella compara el contenido, incluso antes del commit. Excluye archivos ignorados.
export function snapshot(job) {
  const {cwd,branch,origin} = job.repo
  if (git(cwd,'branch','--show-current') !== branch) throw Error('Cambió la rama del trabajo')
  const hash = createHash('sha256').update(origin)
  const changed = git(cwd,'diff','--no-ext-diff','--no-renames','--name-only','-z',origin,'--')
  const untracked = git(cwd,'ls-files','--others','--exclude-standard','-z')
  const paths = new Set((changed+untracked).split('\0').filter(Boolean))
  for (const name of [...paths].sort()) {
    const path = resolve(cwd,name)
    const info = lstatSync(path,{throwIfNoEntry:false})
    hash.update(JSON.stringify([name,info?.mode]))
    if (!info) continue
    if (!info.isFile() && !info.isSymbolicLink()) throw Error('Revisa los archivos del trabajo')
    hash.update(createHash('sha256').update(info.isFile() ? readFileSync(path) : readlinkSync(path)).digest())
  }
  return hash.digest('hex')
}

export function pullRequest(job) {
  const {cwd,branch,base} = job.repo
  if (git(cwd,'status','--porcelain')) throw Error('Hay cambios locales pendientes')
  const result = run(cwd,'gh',['pr','view',branch,'--json','number,state,body,baseRefName,headRefName,headRefOid,isDraft,statusCheckRollup'])
  if (result.status) throw Error('No se pudo consultar el PR con gh')
  const pr = JSON.parse(result.stdout)
  if (pr.baseRefName !== base || pr.headRefName !== branch || pr.headRefOid !== git(cwd,'rev-parse','HEAD') ||
      !new RegExp('\\bCloses\\s+'+job.work+'\\b','i').test(pr.body)) throw Error('Revisa la base, rama, commit y Closes del PR')
  const checks = (pr.statusCheckRollup ?? []).map(c => c.conclusion || c.state || 'PENDING')
  return {number:pr.number,state:pr.state,draft:pr.isDraft,commit:pr.headRefOid,checks}
}

// Solo el estado del PR, sin exigir el worktree: con el repo guardado o, en trabajos anteriores, desde su carpeta.
export function prState(job) {
  const {cwd,branch,slug} = job.repo
  if (!slug && !existsSync(cwd)) throw Error('Sin repositorio conocido ni carpeta del trabajo')
  const result = run(slug ? process.cwd() : cwd,'gh',['pr','view',branch,...(slug ? ['-R',slug] : []),'--json','number,state,headRefName,headRefOid,baseRefName,body,isCrossRepository'])
  if (result.status) throw Error('No se pudo consultar el PR con gh')
  const pr = JSON.parse(result.stdout)
  // Las mismas condiciones que sync: rama y base del trabajo, Closes con su ID y nunca un fork.
  if (pr.headRefName !== branch || pr.baseRefName !== job.repo.base || pr.isCrossRepository !== false ||
      !new RegExp('\\bCloses\\s+'+job.work+'\\b','i').test(pr.body ?? '')) throw Error('Revisa la base, rama, fork y Closes del PR')
  return {number:pr.number,state:pr.state,commit:pr.headRefOid}
}
