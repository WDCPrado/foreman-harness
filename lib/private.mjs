import { realpathSync, mkdirSync, existsSync, lstatSync, readFileSync, writeFileSync, renameSync, unlinkSync, symlinkSync, readlinkSync } from 'node:fs'
import { resolve, join, dirname, isAbsolute } from 'node:path'
import { randomUUID } from 'node:crypto'
import { homedir, tmpdir } from 'node:os'
import { interview, normalizeProfile } from './profile.mjs'
import { createSkill, linkSkill } from './skills.mjs'

export function storage() {
  const location = process.env.FH_HOME ?? join(process.env.XDG_DATA_HOME || join(homedir(),'.local/share'),'foreman-harness')
  const home = resolve(location)
  if (!isAbsolute(location) || [homedir(),tmpdir(),dirname(home)].includes(home)) throw Error('FH_HOME debe ser una carpeta privada dedicada')
  for (let dir = home; ; dir = dirname(dir)) {
    if (lstatSync(dir,{throwIfNoEntry:false})?.isSymbolicLink()) throw Error('Ruta de datos con enlace simbólico')
    const git = join(dir,'.git')
    if (existsSync(join(git,'HEAD')) || lstatSync(git,{throwIfNoEntry:false})?.isFile()) throw Error('La carpeta de datos debe estar fuera de Git')
    if (dirname(dir) === dir) break
  }
  mkdirSync(home,{recursive:true,mode:0o700})
  const info = lstatSync(home)
  if ((info.mode & 0o077) || info.uid !== process.getuid()) throw Error('FH_HOME debe pertenecer al usuario y tener permisos 0700')
  for (const name of ['profile.json','profile.draft.json','brain','brain/MEMORY.md','flow.sqlite','flow.sqlite-journal','flow.sqlite-wal','flow.sqlite-shm']) {
    const stat = lstatSync(join(home,name),{throwIfNoEntry:false})
    if (stat && (stat.isSymbolicLink() || (name === 'brain' ? !stat.isDirectory() : !stat.isFile() || stat.nlink !== 1)))
      throw Error('Ruta privada insegura')
  }
  if (existsSync(join(home,'brain/.git'))) throw Error('Usa brainPath para conectar un brain Git externo')
  return home
}

export function loadProfile(home) {
  const file = join(home,'profile.json')
  if (!existsSync(file)) throw Error('Falta configurar el perfil con fh setup')
  return normalizeProfile(JSON.parse(readFileSync(file,'utf8')))
}

export function memory(home,profile) {
  if (profile.brainPath) {
    const external = realpathSync(profile.brainPath)
    if ((home+'/').startsWith(external+'/') || (external+'/').startsWith(home+'/') || external === '/')
      throw Error('La memoria externa y el perfil necesitan carpetas independientes')
  }
  const index = join(profile.brainPath ?? join(home,'brain'),'MEMORY.md')
  if (!lstatSync(index,{throwIfNoEntry:false})?.isFile()) throw Error('Falta MEMORY.md en la memoria elegida')
  return {index,external:Boolean(profile.brainPath)}
}

const entry = {
  name:'foreman',
  description:'Gestiona encargos con Foreman (fh) al registrar o retomar un trabajo, consultar etapas y evidencias o crear skills locales.',
  steps:[
    'Consulta fh doctor y fh profile para conocer la memoria, herramientas y preferencias locales. Lee el índice de memoria indicado cuando sea relevante. Mantén esos datos fuera del repositorio y de la salida pública.',
    'Usa fh query y fh execute con un objeto JSON por stdin. Consulta {"work":"ID"} antes de actuar. Sin trabajo previo, registra {"action":"create","work":"ID","title":"Resultado"} y al empezar {"action":"start","work":"ID"}. El perfil define las etapas. Solo para el flujo de software A–G incluye "code" al crear. Consulta fh help para los argumentos de cada acción.',
    'Si hay linear.json y el caso es A–F, busca primero la tarjeta. Para crear o iniciar, envía a fh linear el pedido y pasa exactamente los argumentos que devuelve a save_issue. Relee con get_issue (id, status, team, project). Añade esa lectura como card al execute correspondiente. Si falla, reconcilia por ID antes de repetir. GitHub y Linear gestionan revisión y cierre.',
    'Ejecuta solo una acción de actions para el paso step. Para pasos humanos, registra una referencia breve a la evidencia. Para test, usa los archivos reales y consulta el resultado. No declares una verificación pendiente como aprobada. Una autorización de trabajo no permite por sí sola publicar, enviar ni descartar archivos.',
    'Ante fallos repetidos consulta fh improve. Revisa el borrador antes de adoptarlo. Para nuevas skills usa fh skill create con name, description y steps. Enlaza únicamente las aprobadas con fh skill link.'
  ]
}

export async function setup(home, input, edit) {
  const file = join(home,'profile.json')
  if (existsSync(file) && !edit) throw Error('Ya existe un perfil. Usa fh profile para consultarlo o fh setup --edit para cambiarlo')
  const profile = input === undefined ? await interview(home) : normalizeProfile(input)
  if (!profile.brainPath) {
    const dir = join(home,'brain')
    mkdirSync(dir,{recursive:true,mode:0o700})
    const index = join(dir,'MEMORY.md')
    if (!existsSync(index)) writeFileSync(index,'# Memoria local\n\n## Proyectos\n\n## Decisiones\n\n## Preferencias\n',{flag:'wx',mode:0o600})
  }
  const brain = memory(home,profile)
  createSkill(home,entry)
  const clients = profile.clients.length ? linkSkill(home,'foreman',profile.clients).links : []
  const tmp = file+'.'+randomUUID()
  writeFileSync(tmp,JSON.stringify(profile,null,2)+'\n',{flag:'wx',mode:0o600})
  if (edit) renameSync(tmp,file)
  else {
    try { writeFileSync(file,readFileSync(tmp),{flag:'wx',mode:0o600}) }
    finally { unlinkSync(tmp) }
  }
  const draft = join(home,'profile.draft.json')
  if (existsSync(draft)) unlinkSync(draft)
  return {configured:true,brain,clients,steps:profile.steps}
}

export function install(cli) {
  const bin = join(homedir(),'.local/bin')
  mkdirSync(bin,{recursive:true})
  const target = join(bin,'fh')
  const existing = lstatSync(target,{throwIfNoEntry:false})
  if (!existing) symlinkSync(cli,target)
  else if (!existing.isSymbolicLink() || readlinkSync(target) !== cli) throw Error('Ya existe otro fh en ~/.local/bin')
  return {target,cli}
}
