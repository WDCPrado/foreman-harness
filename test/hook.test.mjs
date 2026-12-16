import test from 'node:test'
import assert from 'node:assert/strict'
import { isDeepStrictEqual } from 'node:util'
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, chmodSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { execFileSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'

const cli = fileURLToPath(new URL('../bin/fh.mjs',import.meta.url))
const profile = {name:'Ana',occupation:'Diseñadora',description:'Identidades visuales',tools:[],deliverables:'Marca',
  kind:'software',steps:[{id:'brief',label:'Brief',tools:[]}]}

// Tabla de decisión del recordatorio: un encargo se muestra solo si sigue abierto y la carpeta actual está dentro de la suya.
function restriccionesRecordatorio({cwd,trabajos}, mostrados) {
  const dentro = dir => typeof dir === 'string' && (cwd === dir || cwd.startsWith(dir+'/'))
  const deben = trabajos.filter(t => !['Done','Canceled'].includes(t.status) && (dentro(t.root) || dentro(t.repo?.cwd))).map(t => t.work)
  return [
    ...deben.filter(w => !mostrados.includes(w)).map(w => `falta ${w}`),
    ...mostrados.filter(w => !deben.includes(w)).map(w => `sobra ${w}`),
  ]
}

// Tabla de decisión del seguimiento: solo un PR mergeado o cerrado cambia el estado; lo demás queda igual.
// Un merge cierra solo si el commit mergeado es el que se revisó.
const esperadoSeguimiento = {MERGED:'Done',CLOSED:'Canceled',OPEN:'In Review',error:'In Review'}
function restriccionesSeguimiento(casos, finales) {
  return casos.flatMap(({work,pr,code,commit = 'revisado'}) => {
    const ajeno = pr === 'MERGED' && commit !== 'revisado'
    const esperado = code && !ajeno ? esperadoSeguimiento[pr] : 'In Review'
    return finales[work] === esperado ? [] : [`${work}: ${finales[work]} en vez de ${esperado}`]
  })
}

test('Modelo · recordatorio', () => {
  const trabajos = [{work:'A',status:'In Progress',root:'/p'},{work:'B',status:'Done',root:'/p'},{work:'C',status:'Todo',root:'/p2'}]
  if (!isDeepStrictEqual(restriccionesRecordatorio({cwd:'/p/sub',trabajos},['A']),[])) throw new Error('El recordatorio a mano debe ser factible')
  if (!isDeepStrictEqual(restriccionesRecordatorio({cwd:'/p',trabajos},['A','C']),['sobra C'])) throw new Error('/p2 no está dentro de /p')
})

test('Modelo · seguimiento', () => {
  const casos = [{work:'M',pr:'MERGED',code:'C'},{work:'O',pr:'OPEN',code:'C'},{work:'X',pr:'MERGED',code:'C',commit:'otro'}]
  if (!isDeepStrictEqual(restriccionesSeguimiento(casos,{M:'Done',O:'In Review',X:'In Review'}),[])) throw new Error('El seguimiento a mano debe ser factible')
  if (!isDeepStrictEqual(restriccionesSeguimiento(casos,{M:'Done',O:'Done',X:'Done'}),['O: Done en vez de In Review','X: Done en vez de In Review'])) throw new Error('Un PR abierto no cierra')
})

const encargos = texto => texto.match(/LOGO-\d+/g) ?? []

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(),'fh-hook-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  const home = join(dir,'private'), bin = join(dir,'bin')
  mkdirSync(bin)
  // gh falso: responde según github.json, sin red.
  writeFileSync(join(bin,'gh'),`#!${process.execPath}
const prs = JSON.parse(require('fs').readFileSync(${JSON.stringify(join(dir,'github.json'))},'utf8'))
const pr = prs[process.argv[4]]
if (!pr) process.exit(1)
console.log(JSON.stringify(pr))
`)
  chmodSync(join(bin,'gh'),0o755)
  const env = {...process.env, HOME:dir, FH_HOME:home, PATH:bin+':'+process.env.PATH}
  const run = (args,input,cwd=dir) => execFileSync(process.execPath,[cli,...args],{env,cwd,input:JSON.stringify(input),encoding:'utf8'})
  run(['setup','--json'],profile)
  return {dir,home,run}
}

test('Un encargo sin Git se recuerda en su carpeta y no en una vecina, en Claude y en Codex', t => {
  const {dir,run} = fixture(t)
  const casa = join(dir,'casa'), vecina = join(dir,'casa2')
  mkdirSync(join(casa,'planos'),{recursive:true}); mkdirSync(vecina)
  run(['execute'],{work:'LOGO-1',action:'create',title:'Logo de la panadería'},casa)
  run(['execute'],{work:'LOGO-2',action:'create',title:'Afiche de verano'},vecina)
  run(['execute'],{work:'LOGO-1',action:'start'},casa)
  run(['execute'],{work:'LOGO-3',action:'create',title:'Tarjetas'},casa)
  run(['execute'],{work:'LOGO-3',action:'start'},casa)
  run(['execute'],{work:'LOGO-3',action:'complete',step:'brief',evidence:'Aprobado por el cliente'},casa)
  const trabajos = JSON.parse(run(['query'],{})).map(j => ({...j,root:j.work === 'LOGO-2' ? vecina : casa}))
  assert.equal(trabajos.find(j => j.work === 'LOGO-3').status,'Done')
  for (const cwd of [casa,join(casa,'planos'),vecina,dir]) {
    const claude = run(['hook'],{session_id:'s1',cwd})
    assert.deepEqual(restriccionesRecordatorio({cwd,trabajos},encargos(claude)),[],cwd)
    const codex = JSON.parse(run(['hook','--codex'],{session_id:'s1',cwd})).hookSpecificOutput
    assert.equal(codex.hookEventName,'UserPromptSubmit')
    assert.equal(codex.additionalContext.trim(),claude.trim())
  }
  assert.match(run(['hook'],{cwd:casa}),/LOGO-1 · Logo de la panadería: In Progress, etapa brief\. Acciones: complete/)
  assert.match(run(['hook'],{cwd:dir}),/Sin encargo registrado/)
})

test('Un hook con datos rotos no bloquea al cliente', t => {
  const {run,home} = fixture(t)
  rmSync(join(home,'profile.json'))
  assert.equal(run(['hook'],{cwd:'/'}),'')
})

test('fh sync cierra los PR mergeados o cerrados aunque el worktree ya no exista', t => {
  const {dir,home,run} = fixture(t)
  const casos = [
    {work:'DER-399',pr:'MERGED',code:'C'},{work:'DER-400',pr:'CLOSED',code:'F'},
    {work:'DER-401',pr:'OPEN',code:'C'},{work:'DER-403',pr:'MERGED',code:'C',commit:'otro'},{work:'DER-402',pr:'error',code:'F'},{work:'P-1',pr:'MERGED'},
  ]
  const db = new DatabaseSync(join(home,'flow.sqlite'))
  db.exec('CREATE TABLE IF NOT EXISTS jobs(work TEXT PRIMARY KEY, data TEXT NOT NULL)')
  const github = {}
  for (const {work,pr,code,commit = 'revisado'} of casos) {
    const branch = 'feature/'+work.toLowerCase()
    if (pr !== 'error') github[branch] = {number:Number(work.split('-')[1]),state:pr,headRefName:branch,
      baseRefName:'development',body:'Closes '+work,isCrossRepository:false,headRefOid:commit}
    const steps = code ? [{id:'review'},{id:'pr'}] : [{id:'brief'}]
    db.prepare('INSERT INTO jobs VALUES (?,?)').run(work,JSON.stringify({work,title:work,code,steps,index:code ? 1 : 0,
      status:'In Review',revision:3,commit:'revisado',root:join(dir,'borrado'),repo:{cwd:join(dir,'borrado'),branch,base:'development',slug:'clinica/agenda'}}))
  }
  db.close()
  writeFileSync(join(dir,'github.json'),JSON.stringify(github))
  const resultado = JSON.parse(run(['sync'],{}))
  const finales = Object.fromEntries(JSON.parse(run(['query'],{})).map(j => [j.work,j.status]))
  assert.deepEqual(restriccionesSeguimiento(casos,finales),[])
  assert.deepEqual(resultado.map(r => r.status ?? 'skipped'),['Done','Canceled','skipped','skipped'])
  const evento = JSON.parse(run(['query'],{work:'DER-399'})).history.at(-1)
  assert.deepEqual([evento.action,evento.result,evento.source,evento.proof.pr],['sync','ok','follow',{number:399,state:'MERGED',commit:'revisado'}])
  assert.deepEqual(JSON.parse(run(['sync'],{})).map(r => r.status ?? 'skipped'),['skipped','skipped'],'Repetirlo no vuelve a cerrar')
  // Un PR desde un fork o hacia otra base no cierra el trabajo.
  for (const cambio of [{isCrossRepository:true},{baseRefName:'main'},{body:'Sin referencia'}]) {
    github['feature/der-401'] = {...github['feature/der-401'],state:'MERGED',...cambio}
    writeFileSync(join(dir,'github.json'),JSON.stringify(github))
    run(['sync'],{})
    assert.equal(JSON.parse(run(['query'],{work:'DER-401'})).status,'In Review',JSON.stringify(cambio))
    github['feature/der-401'] = {number:401,state:'OPEN',headRefName:'feature/der-401',baseRefName:'development',body:'Closes DER-401',isCrossRepository:false,headRefOid:'revisado'}
  }
})
