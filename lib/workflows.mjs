import { createHash } from 'node:crypto'
import { openSync, closeSync, readSync, fstatSync, realpathSync, constants } from 'node:fs'
import { extname, sep } from 'node:path'
import { normalizeProfile } from './profile.mjs'

export function workflows(db, profile) {
  db.exec('CREATE TABLE IF NOT EXISTS templates(name TEXT PRIMARY KEY, steps TEXT NOT NULL)')
  function add({name,steps}) {
    if (typeof name !== 'string' || !/^[a-z0-9]+(-[a-z0-9]+)*$/.test(name) || !Array.isArray(steps)) throw Error('Indica nombre y etapas')
    const source = steps.map(item => {
      if (typeof item !== 'string') return item
      const step = profile.steps.find(s => s.id === item)
      if (!step) throw Error('Etapa ausente del perfil')
      return step
    })
    const template = normalizeProfile({...profile,steps:source}).steps
    const data = JSON.stringify(template)
    const existing = db.prepare('SELECT steps FROM templates WHERE name=?').get(name)
    if (existing && existing.steps !== data) throw Error('Ya existe otra plantilla con ese nombre')
    if (!existing) db.prepare('INSERT INTO templates VALUES (?,?)').run(name,data)
    return {name,steps:template}
  }
  function get(name) {
    const row = db.prepare('SELECT steps FROM templates WHERE name=?').get(name)
    if (!row) throw Error('No existe esa plantilla')
    return JSON.parse(row.steps)
  }
  return {add,get,list:()=>db.prepare('SELECT name FROM templates ORDER BY name').all().map(row=>row.name)}
}

export function artifact(root,file,extensions) {
  const path = realpathSync(file)
  const extension = extname(path).slice(1).toLowerCase()
  if (!path.startsWith(root+sep) || !extensions.includes(extension)) throw Error('Formato o ubicación del entregable incorrectos')
  const fd = openSync(path,constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)
  try {
    const {size,mtimeMs} = fstatSync(fd)
    if (!size || !fstatSync(fd).isFile()) throw Error('El entregable debe ser un archivo no vacío')
    const hash = createHash('sha256')
    const buffer = Buffer.alloc(65536)
    let read = 0
    while (read < size) {
      const n = readSync(fd,buffer,0,Math.min(size-read,buffer.length))
      if (!n) throw Error('Lectura incompleta')
      hash.update(buffer.subarray(0,n))
      read += n
    }
    const after = fstatSync(fd)
    if (after.size !== size || after.mtimeMs !== mtimeMs) throw Error('El entregable cambió durante la lectura')
    return {extension,size,sha256:hash.digest('hex')}
  } finally { closeSync(fd) }
}
