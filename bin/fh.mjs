#!/usr/bin/env node
import { readFileSync, existsSync, appendFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { join } from 'node:path'
import { storage, loadProfile, memory, setup, install } from '../lib/private.mjs'
import { createSkill, linkSkill, improve, adopt } from '../lib/skills.mjs'
import { engine, project } from '../lib/flow.mjs'
import { linearPlan } from '../lib/software.mjs'

process.umask(0o077)
const [command,...args] = process.argv.slice(2)
const help = {
  install:'Enlaza el ejecutable en ~/.local/bin/fh',
  setup:'Entrevista reanudable. --json lee el perfil por stdin. --edit reemplaza el perfil para trabajos nuevos',
  doctor:'Comprueba el perfil y la memoria. profile muestra las respuestas privadas',
  query:'JSON por stdin o argumento. {} lista los trabajos. {"work":"ID"} indica acciones e historial',
  execute:{
    create:'work, title. Opcional code A–G en software. En repos con linear.json añade card al crear e iniciar casos A–F',
    start:'work. Para otras acciones incluye también step con el ID de la etapa actual',
    artifact:'file con la ruta del entregable local. Conserva extensión, tamaño y SHA-256',
    complete:'evidence con la referencia del resultado humano',
    workspace:'evidence del entorno. Ejecuta en la rama del trabajo. base por defecto development',
    test:'files con rutas relativas a las pruebas Node .test.js, .test.ts o .test.mjs',
    sync:'Consulta el PR existente por gh, sin escribir en GitHub ni Linear',
    decision:'evidence con el acuerdo',block:'evidence con el motivo',reopen:'to con una etapa anterior y evidence con el motivo'
  },
  linear:'Prepara argumentos para save_issue. create con title, description, type y criteria. start con work y card de la tarjeta pendiente. Relee la tarjeta antes de execute',
  workflow:'list | add {name,steps}. Cada elemento es un id del perfil o una etapa con label, tools y extensions opcionales. Selecciona workflow al crear',
  skill:'create {name,description,steps} | link {name} | adopt {name}. improve lista las propuestas locales',
  remember:'{"note":"..."} agrega una nota al brain local. Una memoria externa usa su propia herramienta'
}
function input() {
  const raw = args.find(a=>a.startsWith('{')) ?? (process.stdin.isTTY ? '{}' : readFileSync(0,'utf8').trim())
  let value
  try { value = JSON.parse(raw || '{}') } catch { throw Error('Se esperaba un objeto JSON') }
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw Error('Se esperaba un objeto JSON')
  return value
}
async function main() {
  if (command === 'help' || command === '--help') return help
  if (command === 'install') return install(fileURLToPath(import.meta.url))
  const home = storage()
  if (command === 'setup' || (!command && !existsSync(join(home,'profile.json'))))
    return setup(home,args.includes('--json') ? input() : undefined,args.includes('--edit'))
  const profile = loadProfile(home)
  if (command === 'profile') return profile
  if (command === 'doctor') return {home,brain:memory(home,profile),steps:profile.steps.length,clients:profile.clients,kind:profile.kind}
  if (command === 'remember') {
    const brain = memory(home,profile)
    if (brain.external) throw Error('La memoria conectada se escribe con su propia herramienta')
    const {note} = input()
    if (typeof note !== 'string' || !note.trim()) throw Error('Falta una nota')
    appendFileSync(brain.index,'\n- '+new Date().toISOString()+' '+note.trim().replace(/\s+/g,' ')+'\n')
    return {saved:true}
  }
  if (command === 'skill') {
    const data = input()
    if (args[0] === 'create') return createSkill(home,data)
    if (args[0] === 'link') return linkSkill(home,data.name,profile.clients)
    if (args[0] === 'adopt') return adopt(home,data.name)
    throw Error('Usa skill create, link o adopt')
  }
  if (command === 'linear') return linearPlan(project(),input())
  const flow = engine(home,profile)
  try {
    if (!command || command === 'query') return flow.query(command ? input() : {})
    if (command === 'workflow' && args[0] === 'list') return flow.templates.list()
    if (command === 'workflow' && args[0] === 'add') return flow.templates.add(input())
    if (command === 'execute') return flow.execute(input())
    if (command === 'improve') return improve(home,flow.history())
    throw Error('Comando desconocido. Consulta fh help')
  } finally { flow.close() }
}

try { console.log(JSON.stringify(await main(),null,2)) }
catch (e) {
  console.error(JSON.stringify({error:e.message,drafts:e.drafts,improvementError:e.improvementError}))
  process.exitCode = 1
}
