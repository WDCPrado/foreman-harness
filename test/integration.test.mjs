import test from 'node:test'
import assert from 'node:assert/strict'
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, existsSync, rmSync, readdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { execFileSync, spawn } from 'node:child_process'
import { once } from 'node:events'

const cli = fileURLToPath(new URL('../bin/fh.mjs',import.meta.url))
const profile = {name:'Sol',occupation:'Ingeniería',description:'Desarrollo',kind:'software',tools:['Git'],steps:[{label:'Constructor'}],deliverables:'Sistema'}
function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(),'fh-integration-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  const home = join(dir,'private'), cwd = join(dir,'project')
  mkdirSync(cwd)
  const env = {...process.env, HOME:dir, FH_HOME:home}
  const options = {env,cwd,encoding:'utf8',stdio:'pipe'}
  const run = (cmd,data={}) => JSON.parse(execFileSync(process.execPath,[cli,...cmd.split(' ')],{...options,input:JSON.stringify(data)}))
  const work = 'ST-1'
  const act = (action,step,more={}) => run('execute',{work,action,step,evidence:'Informe',...more})
  const git = (...args)=>execFileSync('git',args,options)
  return {dir,home,cwd,env,options,run,act,work,git}
}

test('La memoria externa no recibe escrituras ni puede contener el perfil',t=>{
  const {dir,home,run,env} = fixture(t)
  writeFileSync(join(dir,'MEMORY.md'),'original')
  assert.throws(()=>run('setup --json',{...profile,brainPath:dir}))
  assert.ok(!existsSync(join(home,'profile.json')))
  const external = join(dir,'vault')
  mkdirSync(external)
  writeFileSync(join(external,'MEMORY.md'),'original')
  run('setup --json',{...profile,brainPath:external})
  assert.throws(()=>run('remember',{note:'secreto'}))
  assert.deepEqual(readdirSync(external),['MEMORY.md'])
  assert.equal(readFileSync(join(external,'MEMORY.md'),'utf8'),'original')
  env.FH_HOME=join(external,'data')
  mkdirSync(join(external,'.git'))
  writeFileSync(join(external,'.git/HEAD'),'ref: refs/heads/main')
  assert.throws(()=>run('setup --json',profile))
})

test('Un cliente ocupado no reemplaza el perfil anterior ni descarta el borrador',t=>{
  const {dir,home,run} = fixture(t)
  run('setup --json',profile)
  mkdirSync(join(dir,'.claude/skills/foreman'),{recursive:true})
  writeFileSync(join(home,'profile.draft.json'),'{}')
  assert.throws(()=>run('setup --json --edit',{...profile,name:'Otra',clients:['claude']}))
  assert.equal(run('profile').name,profile.name)
  assert.ok(existsSync(join(home,'profile.draft.json')))
})

test('Constructor es una etapa válida. Editar la plantilla conserva el trabajo original',t=>{
  const {run,act} = fixture(t)
  run('setup --json',profile)
  act('create',null,{title:'Maqueta'})
  run('setup --json --edit',{...profile,steps:[{label:'Otra'}]})
  const result = act('start')
  assert.ok(result.actions.includes('complete'))
  assert.equal(act('complete','constructor').status,'Done')
})

test('Un error que se repite en dos encargos crea un borrador sin instalarlo',t=>{
  const {home,run} = fixture(t)
  run('setup --json',profile)
  for (const work of ['v1','v2']) {
    run('execute',{action:'create',work,title:'Campaña'})
    assert.throws(()=>run('execute',{action:'complete',work}))
  }
  assert.equal(readdirSync(join(home,'skill-drafts')).length,1)
  assert.deepEqual(readdirSync(join(home,'skills')),['foreman'])
})

test('Cambiar la prueba en verde se rechaza. La revisión compara el código, incluido lo que se acaba de agregar a Git', async t=>{
  const {cwd,run,git,act,options,work} = fixture(t)
  run('setup --json',profile)
  git('init','-b','feature/st-1')
  const commit = ()=>git('-c','user.name=Test','-c','user.email=test@example.invalid','-c','core.hooksPath=/dev/null','commit','-m','fixture')
  writeFileSync(join(cwd,'linear.json'),JSON.stringify({team:'Studio',project:'App'}))
  git('add','linear.json')
  commit()
  git('update-ref','refs/remotes/origin/development','HEAD')
  const card = {id:work,team:'Studio',project:'App',status:'Todo'}
  assert.throws(()=>act('create',null,{code:'B',title:'Caso'}))
  act('create',null,{code:'B',title:'Caso',card})
  assert.throws(()=>act('start',null,{card}))
  act('start',null,{card:{...card,status:'In Progress'}})
  act('workspace','workspace')
  const ejemplo = (nombre, manual = 3) => `
    import test from "node:test"
    import assert from "node:assert/strict"
    import { saldo } from "./saldo.mjs"

    function esperado(ingreso, gasto) { return ingreso - gasto }

    test("Fórmula · saldo de ${nombre}", () => {
      if (esperado(5, 2) !== ${manual}) throw new Error("Ejemplo incorrecto")
    })
    test("${nombre}", async () => {
      const referencia = esperado(5, 2)
      const real = await saldo(5, 2)
      assert.equal(real, referencia)
    })
  `
  const file = join(cwd,'case.test.mjs')
  const producto = join(cwd,'saldo.mjs')
  const files = ['case.test.mjs']
  writeFileSync(producto,'export function saldo(a,b) { return a+b }')
  writeFileSync(file,ejemplo('caso',4))
  assert.throws(()=>act('test','red',{files}),/Resultado no concluyente/)
  writeFileSync(file,ejemplo('caso'))
  const rojo = act('test','red',{files}).event.proof
  assert.equal(rojo.passed,1)
  assert.equal(rojo.failed,1)
  act('complete','implement')
  writeFileSync(join(cwd,'other.test.mjs'),ejemplo('otro'))
  writeFileSync(producto,`export async function saldo(a,b) {
    await new Promise(r=>setTimeout(r,600))
    return a-b
  }`)
  assert.throws(()=>act('test','tests',{files:['other.test.mjs']}),/Incluye las pruebas que fallaron/)
  const child = spawn(process.execPath,[cli,'execute',JSON.stringify({work,action:'test',step:'tests',files})],options)
  const done = once(child,'close')
  await new Promise(r=>setTimeout(r,250))
  run('execute',{work:'ST-2',action:'create',title:'Otra tarea',code:'G'})
  assert.equal((await done)[0],0)
  const verde = run('query',{work}).history.at(-1).proof
  assert.equal(verde.passed,2)
  assert.equal(verde.failed,0)
  git('add','case.test.mjs','other.test.mjs','saldo.mjs')
  commit()
  writeFileSync(join(cwd,'more.txt'),'Cambio')
  assert.throws(()=>act('complete','review'))
  rmSync(join(cwd,'more.txt'))
  assert.equal(act('complete','review').step,'pr')
  // Un gh falso: el PR se mergea con el commit que pasó revisión y fh sync lo cierra sin abrir el worktree.
  const bin = join(cwd,'..','bin')
  mkdirSync(bin)
  writeFileSync(join(bin,'gh'),`#!${process.execPath}\nconsole.log(require('fs').readFileSync(${JSON.stringify(join(bin,'pr.json'))},'utf8'))`,{mode:0o755})
  options.env.PATH = bin+':'+options.env.PATH
  const pr = state => writeFileSync(join(bin,'pr.json'),JSON.stringify({number:7,state,isDraft:false,body:'Closes '+work,
    baseRefName:'development',headRefName:'feature/st-1',headRefOid:git('rev-parse','HEAD').trim(),isCrossRepository:false,statusCheckRollup:[]}))
  pr('OPEN')
  assert.equal(act('sync','pr').status,'In Review')
  pr('MERGED')
  assert.deepEqual(run('sync').map(r => [r.work,r.status]),[[work,'Done']])
})


test('Una plantilla de impresión se arma con etapas del perfil y exige un archivo verificable para la entrega', t=>{
  const {run,act,cwd} = fixture(t)
  run('setup --json',{...profile,kind:'design',steps:[{label:'Bocetar',tools:['Figma']}]})
  const spec={name:'impresion',steps:['bocetar',{label:'Exportar',tools:['PDF'],extensions:['pdf']}]}
  assert.throws(()=>run('workflow add',{...spec,name:'../../escape'}))
  assert.throws(()=>run('workflow add',{...spec,steps:['falta']}))
  run('workflow add',spec)
  assert.deepEqual(run('workflow list'),['impresion'])
  assert.throws(()=>run('workflow add',{...spec,steps:['bocetar']}))
  act('create',null,{title:'Cartel',workflow:'impresion'})
  assert.deepEqual(act('start').tools,['Figma'])
  assert.ok(act('complete','bocetar').actions.includes('artifact'))
  assert.throws(()=>act('complete','exportar'))
  writeFileSync(join(cwd,'demo.svg'),'contenido')
  assert.throws(()=>act('artifact','exportar',{file:'demo.svg'}))
  writeFileSync(join(cwd,'demo.pdf'),'')
  assert.throws(()=>act('artifact','exportar',{file:'demo.pdf'}))
  writeFileSync(join(cwd,'demo.pdf'),'contenido')
  const done=act('artifact','exportar',{file:'demo.pdf'})
  assert.equal(done.status,'Done')
  assert.equal(done.event.proof.sha256.length,64)
  assert.ok(!JSON.stringify(done).includes('contenido'))
})

test('Al aprender de dos errores se ofrece la comprobación solo en ese paso y se registra el resultado', t=>{
  const {run} = fixture(t)
  run('setup --json',profile)
  for (const work of ['a','b','c']) {
    run('execute',{action:'create',work,title:'Campaña'})
    run('execute',{action:'start',work})
    if(work!=='c') assert.throws(()=>run('execute',{work,step:'constructor',action:'complete'}))
  }
  const advice=run('query',{work:'c'}).advice
  assert.equal(advice.length,1)
  const result=run('execute',{work:'c',step:'constructor',action:'complete',evidence:'Visto bueno'})
  assert.equal(result.event.advice,advice[0].name)
  assert.deepEqual(run('query',{work:'c'}).advice,[])
})

test('Linear exige la lectura actual para iniciar y jamás prepara una reapertura de una tarjeta terminada', t=>{
  const {run,cwd,work} = fixture(t)
  run('setup --json',profile)
  writeFileSync(join(cwd,'linear.json'),JSON.stringify({team:'Studio',project:'App'}))
  const start = {action:'start',work}
  assert.throws(()=>run('linear',start))
  const card = {team:'Studio',project:'App',id:work,status:'Done'}
  assert.throws(()=>run('linear',{...start,card}))
  assert.deepEqual(run('linear',{...start,card:{...card,status:'Todo'}}),{id:work,state:'In Progress'})
})
