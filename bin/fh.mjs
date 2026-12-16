#!/usr/bin/env node
import { readFileSync, existsSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { join, dirname } from 'node:path'
import { storage, loadProfile, memory, install } from '../lib/private.mjs'
import { setup, doctor } from '../lib/setup.mjs'
import { nextQuestion } from '../lib/profile.mjs'
import { checkBrain, remember } from '../lib/brain.mjs'
import { createSkill, linkSkill, improve, adopt } from '../lib/skills.mjs'
import { engine, project } from '../lib/flow.mjs'
import { linearPlan } from '../lib/software.mjs'

process.umask(0o077)
const [command,...args] = process.argv.slice(2)
const help = {
  install:'Enlaza el ejecutable en ~/.local/bin/fh',
  setup:'Instala o repara. --next recibe {answers} por stdin. --plan anticipa cambios. --json lee el perfil. --edit lo cambia. --obsidian none|existing|install',
  doctor:'Comprueba la instalación sin modificarla. profile muestra las respuestas privadas',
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
  hook:'Para UserPromptSubmit de Claude o Codex (--codex). Lee el JSON del cliente por stdin y entrega los encargos abiertos de la carpeta',
  sync:'Perfil software. Cierra los trabajos cuyo PR se mergeó o cerró, aunque ya no exista el worktree',
  brain:'check diagnostica índices y enlaces del brain local',
  remember:'{"note":"..."} agrega una nota al brain local. section y title son opcionales. Una memoria externa usa su propia herramienta'
}
function input() {
  const raw = args.find(a=>a.startsWith('{')) ?? (process.stdin.isTTY ? '{}' : readFileSync(0,'utf8').trim())
  let value
  try { value = JSON.parse(raw || '{}') } catch { throw Error('Se esperaba un objeto JSON') }
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw Error('Se esperaba un objeto JSON')
  return value
}
// Un hook nunca bloquea al cliente: ante cualquier error calla.
function hook() {
  try {
    const {cwd} = JSON.parse(readFileSync(0,'utf8') || '{}')
    const flow = engine(storage(false),loadProfile(storage(false)))
    let jobs
    try { jobs = flow.context(typeof cwd === 'string' ? cwd : process.cwd()) } finally { flow.close() }
    const text = jobs.length
      ? '[foreman] Encargos abiertos en esta carpeta. Registra cada avance con fh execute (skill foreman):\n' +
        jobs.map(j => `- ${j.work} · ${j.title}: ${j.status}${j.step ? `, etapa ${j.step}` : ''}. Acciones: ${j.actions.join(', ')}`).join('\n')
      : '[foreman] Sin encargo registrado en esta carpeta. Si este pedido es un trabajo, abre la skill foreman y regístralo con fh execute create.'
    console.log(args.includes('--codex') ? JSON.stringify({hookSpecificOutput:{hookEventName:'UserPromptSubmit',additionalContext:text}}) : text)
  } catch {}
}

async function main() {
  if (command === 'help' || command === '--help') return help
  const cli = fileURLToPath(import.meta.url)
  if (command === 'install') return install(cli)
  if (command === 'setup' && args[0] === '--next' && args.length === 1)
    return nextQuestion(input().answers)
  const home = storage(false)
  if (command === 'setup' || (!command && !existsSync(join(home,'profile.json')))) {
    const options = {}
    for (let i = 0; i < args.length; i++) {
      const arg = args[i]
      if (arg === '--obsidian' && args[i+1]) options.mode = args[++i]
      else if (arg === '--json') options.input = input()
      else if (arg === '--edit') options.edit = true
      else if (arg === '--plan') options.plan = true
      else throw Error('Opción de setup inválida: '+arg)
    }
    return setup(cli,options)
  }
  if (command === 'doctor') return doctor(home,cli)
  const profile = loadProfile(home)
  if (command === 'profile') return profile
  if (command === 'remember' || (command === 'brain' && args[0] === 'check')) {
    const brain = memory(home,profile)
    if (brain.external) {
      if (command === 'brain') return {...brain,ok:true,scope:'index'}
      throw Error('La memoria conectada se escribe con su propia herramienta')
    }
    return command === 'brain' ? checkBrain(dirname(brain.index)) : remember(dirname(brain.index),input())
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
    if (command === 'sync') return flow.follow()
    throw Error('Comando desconocido. Consulta fh help')
  } finally { flow.close() }
}

if (command === 'hook') hook()
else try {
  const result = await main()
  console.log(JSON.stringify(result,null,2))
  if (result?.configured === false || result?.ok === false || result?.plan?.some(step=>step.status === 'failed')) process.exitCode = 1
}
catch (e) {
  console.error(JSON.stringify({error:e.message,checks:e.checks,drafts:e.drafts,improvementError:e.improvementError}))
  process.exitCode = 1
}
