import { constants, closeSync, fstatSync, lstatSync, mkdirSync, openSync, readFileSync, opendirSync, writeFileSync, unlinkSync } from 'node:fs'
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path'

const sections = new Map([
  ['contextos', ['Contextos', 'Situaciones y ámbitos que ayudan a entender el trabajo.']],
  ['proyectos', ['Proyectos', 'Objetivos, estado y referencias de cada proyecto.']],
  ['decisiones', ['Decisiones', 'Decisiones tomadas y motivos que las sostienen.']],
  ['tecnicas', ['Técnicas', 'Procedimientos y aprendizajes que conviene reutilizar.']],
  ['forma-de-trabajo', ['Forma de trabajo', 'Acuerdos y preferencias para colaborar.']]
])
const maxBytes = 1024 * 1024
const maxEntries = 2000
const maxTotalBytes = 8 * maxBytes
const maxDepth = 12

function safeStat(path, kind) {
  const stat = lstatSync(path, { throwIfNoEntry: false })
  if (!stat) return undefined
  if (stat.isSymbolicLink()) throw Error(`Enlace simbólico inseguro: ${path}`)
  if (typeof process.getuid === 'function' && stat.uid !== process.getuid()) throw Error(`Ruta de otro usuario: ${path}`)
  if (kind === 'directory' ? !stat.isDirectory() : !stat.isFile() || stat.nlink !== 1)
    throw Error(`Ruta insegura o enlace duro: ${path}`)
  if (kind === 'directory' && lstatSync(join(path,'.git'),{throwIfNoEntry:false})) throw Error('El brain local debe estar fuera de Git')
  return stat
}

function rootPath(dir, create = false) {
  if (typeof dir !== 'string' || !isAbsolute(dir)) throw Error('El brain requiere una ruta absoluta')
  const root = resolve(dir)
  if (root === dirname(root) || root.split(sep).includes('.git')) throw Error('El brain requiere una carpeta local dedicada fuera de Git')
  // Los ancestros se inspeccionan sin seguir enlaces y sin crearlos hasta validar toda la ruta.
  const ancestors = []
  for (let current = root; ; current = dirname(current)) {
    ancestors.unshift(current)
    if (current === dirname(current)) break
  }
  for (const current of ancestors) {
    const stat = lstatSync(current, { throwIfNoEntry: false })
    if (stat?.isSymbolicLink()) throw Error(`Enlace simbólico inseguro: ${current}`)
    if (stat && !stat.isDirectory()) throw Error(`La ruta no es una carpeta: ${current}`)
    const git = join(current, '.git')
    const gitStat = lstatSync(git, { throwIfNoEntry: false })
    if (gitStat && (current === root || !gitStat.isDirectory() || lstatSync(join(git, 'HEAD'), { throwIfNoEntry: false })))
      throw Error('El brain local debe estar fuera de Git')
  }
  if (create) {
    // Los padres existentes pueden ser compartidos (por ejemplo /tmp), pero la carpeta elegida debe ser propia.
    safeStat(root, 'directory')
    mkdirSync(root, { recursive: true, mode: 0o700 })
  }
  if (!safeStat(root, 'directory')) throw Error('No existe la carpeta del brain')
  return root
}

function readNote(path) {
  const before = safeStat(path, 'file')
  if (!before) return undefined
  if (before.size > maxBytes) throw Error(`La nota supera el límite de lectura: ${path}`)
  const fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW)
  try {
    const actual = fstatSync(fd)
    if (!actual.isFile() || actual.nlink !== 1 || actual.ino !== before.ino || actual.dev !== before.dev || actual.size > maxBytes)
      throw Error(`La nota cambió o es insegura: ${path}`)
    return readFileSync(fd, 'utf8')
  } finally { closeSync(fd) }
}

function createFile(path, content) {
  const fd = openSync(path, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, 0o600)
  try { writeFileSync(fd, content); return fstatSync(fd) } finally { closeSync(fd) }
}

function append(path, text) {
  const before = safeStat(path, 'file')
  if (!before) throw Error(`Falta el índice: ${path}`)
  const fd = openSync(path, constants.O_WRONLY | constants.O_APPEND | constants.O_NOFOLLOW)
  try {
    const actual = fstatSync(fd)
    if (!actual.isFile() || actual.nlink !== 1 || actual.ino !== before.ino || actual.dev !== before.dev)
      throw Error(`El índice cambió o es inseguro: ${path}`)
    if (actual.size + Buffer.byteLength(text) > maxBytes) throw Error('El índice supera el límite de escritura')
    writeFileSync(fd, text)
  } finally { closeSync(fd) }
}

export function initBrain(dir, apply = true) {
  const root = rootPath(dir, apply)
  const index = join(root, 'MEMORY.md')
  // Valida todos los destinos existentes antes de agregar contenido.
  const previous = readNote(index)
  const missing = []
  const links = wikiTargets(previous ?? '')
  for (const section of sections.keys()) {
    safeStat(join(root, section), 'directory')
    const subindex = readNote(join(root, section, 'README.md'))
    const target = section+'/README'
    if (!links.includes(target) && !links.includes(target+'.md')) missing.push(`- [[${target}]]`)
    if (!apply && subindex === undefined) missing.push(section+'/README.md')
  }
  if (!apply) return {missing}
  if (previous === undefined) createFile(index, '# Memoria local\n\nÍndice de notas locales. Guarda información útil para retomar el trabajo.\n')
  for (const [section, [title, description]] of sections) {
    mkdirSync(join(root, section), { recursive: true, mode: 0o700 })
    const subindex = join(root, section, 'README.md')
    if (readNote(subindex) === undefined) createFile(subindex, `# ${title}\n\n${description}\n\n## Notas\n`)
  }
  if (missing.length) append(index, `\n## Índices locales\n\n${missing.join('\n')}\n`)
  return { index }
}

function wikiTargets(content) {
  // Los ejemplos de código no son referencias de navegación.
  const prose = content.replace(/^(`{3,}|~{3,})[^\n]*\n[\s\S]*?^\1[^\n]*$/gm, '').replace(/`[^`\n]*`/g, '')
  return [...prose.matchAll(/\[\[([^\]\n]+)\]\]/g)].map(match => match[1].split('|')[0].split('#')[0].trim()).filter(Boolean)
}

export function checkBrain(dir) {
  const issues = []
  let root
  try { root = rootPath(dir) } catch (error) { return { ok: false, issues: [error.message] } }
  const notes = new Map()
  let entries = 0
  let exceeded = false
  let totalBytes = 0
  function walk(folder, depth) {
    if (depth > maxDepth) { issues.push(`Se alcanzó el límite de profundidad: ${relative(root, folder)}`); return }
    const directory = opendirSync(folder)
    try {
      let entry
      while ((entry = directory.readSync()) !== null) {
        if (++entries > maxEntries) {
          if (!exceeded) issues.push(`Se alcanzó el límite de ${maxEntries} entradas`)
          exceeded = true
          return
        }
        const path = join(folder, entry.name)
        const name = relative(root, path).split(sep).join('/')
        if (entry.name === '.git') { issues.push(`Carpeta Git no permitida: ${name}`); continue }
        try {
          if (entry.isDirectory()) { safeStat(path, 'directory'); walk(path, depth + 1) }
          else if (entry.isSymbolicLink()) issues.push(`Enlace simbólico inseguro: ${name}`)
          else if (entry.name.endsWith('.md')) {
            const size = safeStat(path, 'file').size
            if (totalBytes + size > maxTotalBytes) {
              issues.push('Se alcanzó el límite total de lectura de 8 MiB')
              exceeded = true
              return
            }
            totalBytes += size
            const content = readNote(path)
            if (content === undefined) throw Error(`La nota desapareció: ${name}`)
            notes.set(name, content)
          }
        } catch (error) { issues.push(error.message) }
        if (exceeded) return
      }
    } finally { directory.closeSync() }
  }
  try { walk(root, 0) } catch (error) { issues.push(error.message) }
  const expected = ['MEMORY.md', ...[...sections.keys()].map(section => `${section}/README.md`)]
  for (const index of expected) if (!notes.has(index)) issues.push(`Falta el índice: ${index}`)
  const edges = new Map()
  for (const [name, content] of notes) {
    const targets = []
    for (const link of wikiTargets(content)) {
      if (link.includes('\\') || link.includes('\0') || isAbsolute(link) || link.split('/').includes('.git')) {
        issues.push(`Enlace inseguro en ${name}: ${link}`)
        continue
      }
      const file = link.endsWith('.md') ? link : `${link}.md`
      const rootCandidate = resolve(root, file)
      const localCandidate = resolve(root, dirname(name), file)
      if (!rootCandidate.startsWith(root + sep) && !localCandidate.startsWith(root + sep)) {
        issues.push(`Enlace fuera del brain en ${name}: ${link}`)
        continue
      }
      const rootName = relative(root, rootCandidate).split(sep).join('/')
      const localName = relative(root, localCandidate).split(sep).join('/')
      const matches = notes.has(rootName) ? [rootName] : notes.has(localName) ? [localName]
        : !link.includes('/') ? [...notes.keys()].filter(note => basename(note) === file) : []
      if (matches.length === 1) targets.push(matches[0])
      else issues.push(`Enlace ${matches.length ? 'ambiguo' : 'faltante'} en ${name}: ${link}`)
    }
    edges.set(name, targets)
  }
  const reachable = new Set()
  const pending = ['MEMORY.md']
  while (pending.length) {
    const name = pending.pop()
    if (reachable.has(name)) continue
    reachable.add(name)
    pending.push(...(edges.get(name) ?? []))
  }
  for (const name of notes.keys()) if (!reachable.has(name)) issues.push(`Nota huérfana: ${name}`)
  return { ok: issues.length === 0, issues }
}

export function remember(dir, input) {
  if (!input || typeof input !== 'object' || typeof input.note !== 'string' || !input.note.trim()) throw Error('La nota debe ser texto no vacío')
  const { note, section, title } = input
  if (Buffer.byteLength(note) > maxBytes / 2) throw Error('La nota supera el límite de escritura')
  if (section !== undefined && !sections.has(section)) throw Error('Sección de memoria desconocida')
  if (title !== undefined && (typeof title !== 'string' || !title.trim() || title.length > 160 || /[\x00-\x1f\x7f/\\\[\]{}<>:|?*]/.test(title) || title.startsWith('.') || title.endsWith('.')))
    throw Error('El título no es seguro')
  const root = rootPath(dir)
  const index = join(root, 'MEMORY.md')
  readNote(index)
  const date = new Date().toISOString()
  if (section === undefined && title === undefined) {
    append(index, `\n- ${date} ${note.trim().replace(/\s+/g, ' ')}\n`)
    return { saved: true, index }
  }
  const destination = section ?? 'contextos'
  safeStat(join(root, destination), 'directory')
  const subindex = join(root, destination, 'README.md')
  if (readNote(subindex) === undefined) throw Error('Inicializa los índices locales antes de guardar una nota con sección')
  const heading = title?.trim() ?? 'Nota'
  const slug = heading.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 80) || 'nota'
  const prefix = `${date.slice(0, 10)}-${slug}`
  let filename, file, created, link
  for (let suffix = 1; suffix <= maxEntries; suffix++) {
    filename = `${prefix}${suffix === 1 ? '' : `-${suffix}`}.md`
    file = join(root, destination, filename)
    link = `\n- [[${destination}/${filename.slice(0, -3)}]]\n`
    if (safeStat(subindex,'file').size + Buffer.byteLength(link) > maxBytes) throw Error('El índice supera el límite de escritura')
    try {
      created = createFile(file, `---\ntitle: ${JSON.stringify(heading)}\ndate: ${date}\nsection: ${destination}\n---\n\n# ${heading}\n\n${note.trim()}\n`)
      break
    } catch (error) {
      if (error.code !== 'EEXIST' || suffix === maxEntries) throw error
    }
  }
  try { append(subindex,link) }
  catch (error) {
    const current = lstatSync(file,{throwIfNoEntry:false})
    if (current?.ino === created.ino && current.dev === created.dev && current.ctimeMs === created.ctimeMs) unlinkSync(file)
    throw error
  }
  return { saved: true, index, file }
}
