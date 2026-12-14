import { appendFileSync, existsSync, constants, statSync, realpathSync, accessSync } from 'node:fs'
import { join, delimiter } from 'node:path'
import { isDeepStrictEqual } from 'node:util'
import { entry, install, loadProfile, memory, saveProfile, storage } from './private.mjs'
import { normalizeProfile, interview } from './profile.mjs'
import { createSkill, linkSkill } from './skills.mjs'
import { initBrain, checkBrain } from './brain.mjs'
import { obsidian } from './obsidian.mjs'

function check(id,task) {
  try { return {status:'ok',...task(),id} }
  catch (e) { return {id,status:'failed',message:e.message} }
}

function runtime() {
  if (process.platform !== 'linux' || Number(process.versions.node.split('.')[0]) < 24)
    throw Error('Foreman requiere Linux y Node.js 24 o superior')
  return {platform:process.platform,node:process.version}
}

function command(cli,plan) {
  const {target,linked} = install(cli,false)
  if (!linked) return {status:plan ? 'pending' : 'failed',target,message:'Falta instalar fh'}
  accessSync(target,constants.X_OK)
  const found = (process.env.PATH ?? '').split(delimiter).filter(Boolean).map(dir=>join(dir,'fh')).find(file=>{
    try { accessSync(file,constants.X_OK); return statSync(file).isFile() } catch { return false }
  })
  if (!found || realpathSync(found) !== cli)
    return {status:'warning',target,message:'Añade ~/.local/bin al inicio de PATH. Puedes usar '+target}
  return {target}
}

function clients(home,profile,plan) {
  const {present} = createSkill(home,entry,false)
  if (!profile.clients.length && present) return {status:'skipped'}
  const links = profile.clients.length ? linkSkill(home,entry.name,profile.clients,false).links : []
  const missing = links.filter(link=>link.created).map(link=>link.client)
  if (missing.length || !present)
    return {status:plan ? 'pending' : 'failed',missing,message:'Falta la skill de Foreman o alguno de sus enlaces'}
  return {linked:profile.clients}
}

function brain(home,profile,plan) {
  const dir = join(home,'brain')
  if (profile.brainPath) return memory(home,profile)
  if (plan && !existsSync(dir)) return {status:'pending',dir}
  const {missing} = initBrain(dir,false)
  if (missing.length) return {status:plan ? 'pending' : 'failed',missing,message:'Faltan índices o enlaces de la memoria local'}
  const result = checkBrain(dir)
  if (!result.ok) return {status:'warning',issues:result.issues}
  return memory(home,profile)
}

function inspect(home,cli,profile,current,plan=false) {
  return [
    check('runtime',runtime),
    check('command',()=>command(cli,plan)),
    check('brain',()=>brain(home,profile,plan)),
    check('clients',()=>clients(home,profile,plan)),
    {id:'profile',status:isDeepStrictEqual(profile,current) ? 'ok' : 'pending'},
    check('obsidian',()=>plan ? {mode:profile.obsidian,status:profile.obsidian === 'none' ? 'skipped' : 'pending'}
      : obsidian(profile.obsidian,profile.brainPath ?? join(home,'brain'))),
  ]
}

export function doctor(home,cli) {
  let profile
  try { profile = loadProfile(home) }
  catch (error) { return {home,configured:false,checks:incomplete(cli,'failed',error.message)} }
  const checks = inspect(home,cli,profile,profile)
  return report(home,profile,checks)
}

function report(home,profile,checks) {
  const configured = checks.every(step=>step.status !== 'failed')
  return {home,configured,checks,steps:profile.steps.length,kind:profile.kind,clients:profile.clients,
    brain:{index:join(profile.brainPath ?? join(home,'brain'),'MEMORY.md'),external:Boolean(profile.brainPath)}}
}

function record(home,id,status) {
  const event = {date:new Date().toISOString(),id,status}
  appendFileSync(join(home,'setup.jsonl'),JSON.stringify(event)+'\n',
    {mode:0o600,flag:constants.O_CREAT | constants.O_WRONLY | constants.O_APPEND | constants.O_NOFOLLOW})
}

function incomplete(cli,status,message) {
  return [check('runtime',runtime), check('command',()=>command(cli,status==='pending')),
    {id:'profile',status,message}, ...['brain','clients','obsidian'].map(id=>({id,status:'skipped'}))]
}

export async function setup(cli,{input,edit,plan,mode}) {
  const home = storage(false)
  const current = existsSync(join(home,'profile.json')) ? loadProfile(home) : undefined
  if (mode !== undefined && (!current || edit || input !== undefined))
    throw Error('Usa --obsidian solo para cambiar la opción de un perfil ya guardado')
  if (input === undefined && (!current || edit)) {
    if (plan) return {interview:true,plan:incomplete(cli,'pending','Falta completar la entrevista')}
    runtime()
    storage()
    input = await interview(home)
  }
  const requested = input === undefined ? current : normalizeProfile(input)
  if (current && !edit && !isDeepStrictEqual(current,requested))
    throw Error('Ya existe otro perfil. Usa setup --edit para cambiarlo')
  const profile = mode === undefined ? requested : normalizeProfile({...requested,obsidian:mode})
  const before = inspect(home,cli,profile,current,true)
  if (plan) return {plan:before}
  const failed = before.find(step=>step.status === 'failed')
  if (failed) throw Error(failed.id+': '+failed.message)
  storage()
  const checks = []
  function apply(id,task) {
    const result = check(id,task)
    checks.push(result)
    record(home,id,result.status)
    if (result.status === 'failed')
      throw Object.assign(Error(result.message ?? 'Revisa el paso '+id),{checks})
  }
  apply('runtime',runtime)
  apply('command',()=>{
    install(cli)
    return command(cli,false)
  })
  apply('brain',()=>{
    if (!profile.brainPath) initBrain(join(home,'brain'))
    return brain(home,profile,false)
  })
  apply('clients',()=>{
    createSkill(home,entry)
    if (profile.clients.length) linkSkill(home,entry.name,profile.clients)
    return clients(home,profile,false)
  })
  apply('profile',()=>{
    if (!isDeepStrictEqual(profile,current)) saveProfile(home,profile,Boolean(current))
    if (!isDeepStrictEqual(profile,loadProfile(home))) throw Error('El perfil guardado no coincide')
  })
  apply('obsidian',()=>obsidian(profile.obsidian,profile.brainPath ?? join(home,'brain'),true))
  return report(home,profile,checks)
}
