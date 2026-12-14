import test from 'node:test'
import assert from 'node:assert/strict'
import { stages, linearPlan, verifyReceipt, testRun } from '../lib/software.mjs'
import { mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

test('Una consulta termina sin PR y una regla nueva exige contrato, rojo, verde y revisión', () => {
  const ids = c => stages(c).map(s => s.id)
  assert.deepEqual(ids('G'), ['research'])
  assert.deepEqual(ids('C'), ['workspace','contract','red','implement','tests','review','pr'])
  assert.ok(!ids('D').includes('tests'))
  assert.throws(() => stages('H'))
})

test('Registrar e iniciar son las únicas escrituras de estado en Linear', () => {
  const project = {team:'Studio',project:'Print'}
  const input = {action:'create',title:'Imprime el cartel',description:'Encargo',criteria:['Vista aprobada','PDF exportado'], type:'Feature',state:'Backlog'}
  const args = linearPlan(project,input)
  assert.equal(args.state,'Todo')
  assert.equal(args.project,project.project)
  assert.equal(args.assignee,'me')
  assert.throws(() => linearPlan(project,{...input,criteria:[]}))
  assert.throws(() => linearPlan(project,{action:'start',work:'ST-1'}))
  assert.throws(() => linearPlan(project,{action:'finish',work:'ST-1'}))
  const card = {id:'ST-1',status:'Todo',project:'Print',team:'Studio'}
  verifyReceipt(project,'ST-1','Todo',card)
  assert.deepEqual(linearPlan(project,{action:'start',work:'ST-1',card}),{id:'ST-1',state:'In Progress'})
  for (const change of [{id:'ST-2'},{status:'Backlog'},{project:'Other'},{team:'Other'}])
    assert.throws(() => verifyReceipt(project,'ST-1','Todo',{...card,...change}))
})

test('Una prueba roja exige una aserción fallida y la verde exige pruebas ejecutadas', () => {
  const dir = mkdtempSync(join(tmpdir(),'fh-tests-'))
  const run = source => {
    writeFileSync(join(dir,'example.test.mjs'),source)
    return testRun(dir,['example.test.mjs'])
  }
  assert.throws(() => run(''))
  assert.throws(() => run('throw Error("no arrancó")'))
  const setup = "import test from 'node:test'; import assert from 'node:assert/strict';"
  assert.equal(run(setup + "test('ejemplo',()=>assert.equal(1,2))").failed,1)
  assert.equal(run(setup + "test('ejemplo',()=>assert.equal(1,1))").passed,1)
  assert.throws(() => testRun(dir,['../other.test.js']))
})
