import { DatabaseSync } from 'node:sqlite'
import { join } from 'node:path'
import { readFileSync, existsSync } from 'node:fs'
import { stages, verifyReceipt, testRun, workspace, snapshot, pullRequest, prState } from './software.mjs'
import { workflows, artifact } from './workflows.mjs'
import { improve, recommendation } from './skills.mjs'

function requireStep(condition, message) {
  if (!condition) throw Object.assign(Error(message),{blocked:true})
}

function current(job) { return job.steps[job.index] }

function state(job) {
  const step = current(job)
  const fixed = job.code ? {red:'test',tests:'test',workspace:'workspace',pr:'sync'} : {}
  const actions = job.status === 'Todo' ? ['start'] : step
    ? [step.extensions ? 'artifact' : Object.hasOwn(fixed,step.id) ? fixed[step.id] : 'complete','decision','block',...(job.index ? ['reopen'] : [])] : []
  return {work:job.work,title:job.title,status:job.status,step:step?.id ?? null,label:step?.label,
    tools:step?.tools ?? [],actions,steps:job.steps,workflow:job.workflow,code:job.code,linear:job.linear}
}

export function project() {
  const {team,project} = JSON.parse(readFileSync('linear.json','utf8'))
  requireStep(typeof team === 'string' && typeof project === 'string' && team && project,'Revisa linear.json')
  return {team,project}
}

function receipt(job, status, input) {
  if (!job.linear) return
  try { verifyReceipt(job.linear,job.work,status,input.card) }
  catch (error) { requireStep(false,error.message) }
}

function transition(job, input, profile, proof, templates) {
  const {work, action, code, title, evidence} = input
  if (action === 'create') {
    requireStep(!job,'El trabajo ya está registrado')
    requireStep(typeof title === 'string' && title.trim(),'Falta el título')
    requireStep(code === undefined || profile.kind === 'software','El perfil no usa casos de software')
    requireStep(!input.workflow || code === undefined,'Elige plantilla o caso')
    const steps = input.workflow ? templates.get(input.workflow) : code === undefined ? profile.steps : stages(code).map(step=>{
      const configured = profile.steps.find(s=>s.id === step.id)
      return configured ? {...step,tools:configured.tools} : step
    })
    const linear = code && code !== 'G' && existsSync('linear.json') ? project() : undefined
    const next = {work,title,code,steps,linear,root:process.cwd(),workflow:input.workflow,index:-1,status:'Todo'}
    receipt(next,'Todo',input)
    return next
  }
  requireStep(job && state(job).actions.includes(action),'Acción no disponible. Consulta el trabajo con query')
  if (action === 'start') {
    receipt(job,'In Progress',input)
    job.index = 0
    job.status = 'In Progress'
    return job
  }

  const step = current(job).id
  requireStep(step === input.step, 'El paso actual es '+step)
  if (['complete','block','decision','reopen','workspace'].includes(action)) {
    requireStep(typeof evidence === 'string' && evidence.trim() && evidence.length <= 2000,'Falta evidencia breve del paso')
    proof.note = evidence
    proof.source = 'declared'
  }
  if (action === 'decision' || action === 'block') return job
  if (action === 'reopen') {
    const index = job.steps.findIndex(s => s.id === input.to)
    requireStep(index >= 0 && index < job.index, 'Elige una etapa anterior')
    job.index = index
    job.status = 'In Progress'
    delete job.review
    const green = job.steps.findIndex(s => s.id === 'tests')
    if (index <= green) delete job.green
    return job
  }
  if (action === 'artifact') Object.assign(proof,artifact(job.root,input.file,current(job).extensions))
  if (action === 'workspace') {
    job.repo = workspace(work,input.base ?? 'development')
    proof.branch = job.repo.branch
    proof.base = job.repo.origin
  }
  if (action === 'test') {
    requireStep(process.cwd() === job.repo.cwd || process.cwd().startsWith(job.repo.cwd+'/'),'Ejecuta desde el worktree')
    const fingerprint = snapshot(job)
    const {paths,...counts} = testRun(process.cwd(),input.files)
    Object.assign(proof,counts,{fingerprint,files:input.files})
    if (snapshot(job) !== fingerprint) throw Error('El código cambió durante la prueba')
    if (step === 'red') {
      job.red = paths
      if (!counts.failed) throw Error('Falta reproducir el fallo')
    } else {
      requireStep(job.red?.every(path => paths.includes(path)),'Incluye las pruebas que fallaron en rojo')
      if (counts.failed) throw Error('Hay pruebas pendientes')
      job.green = fingerprint
    }
  }
  if (job.code && step === 'review') {
    const fingerprint = snapshot(job)
    requireStep(!job.green || job.green === fingerprint,'El código cambió. Reabre tests')
    proof.fingerprint = job.review = fingerprint
  }
  if (action === 'sync') {
    requireStep(job.review === snapshot(job),'El código cambió. Reabre la etapa que corresponda')
    proof.pr = pullRequest(job)
    // El commit que pasó revisión y sync; el seguimiento automático solo cierra un merge de ese mismo commit.
    job.commit = proof.pr.commit
    if (proof.pr.state === 'OPEN') {
      job.status = proof.pr.draft ? 'In Progress' : 'In Review'
      return job
    }
    requireStep(['CLOSED','MERGED'].includes(proof.pr.state),'PR sin estado confirmado')
    job.status = proof.pr.state === 'MERGED' ? 'Done' : 'Canceled'
    job.index++
    return job
  }
  job.index++
  if (!current(job)) job.status = 'Done'
  return job
}

export function engine(home,profile) {
  const db = new DatabaseSync(join(home,'flow.sqlite'))
  db.exec('PRAGMA busy_timeout=5000; CREATE TABLE IF NOT EXISTS jobs(work TEXT PRIMARY KEY, data TEXT NOT NULL); CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY, work TEXT NOT NULL, data TEXT NOT NULL); CREATE INDEX IF NOT EXISTS by_work ON events(work,id)')
  const templates = workflows(db,profile)
  const get = work => JSON.parse(db.prepare('SELECT data FROM jobs WHERE work=?').get(work)?.data ?? 'null')
  function history(work) {
    const rows = work ? db.prepare('SELECT data FROM events WHERE work=? ORDER BY id').all(work)
      : db.prepare('SELECT data FROM events ORDER BY id').all()
    return rows.map(row => JSON.parse(row.data))
  }
  function query({work}) {
    if (!work) return db.prepare('SELECT data FROM jobs ORDER BY work').all().map(row=>state(JSON.parse(row.data)))
    const job = get(work)
    const view = job ? state(job) : {work,actions:['create']}
    const advice = view.actions.map(action => recommendation(home,action,view.step ?? view.status ?? 'entry')).filter(Boolean)
    return {...view,history:history(work),advice}
  }
  // Persiste el trabajo y su evento juntos. Si otra sesión lo cambió entre medio, solo queda el evento bloqueado.
  function save(work, job, event, revision, error) {
    db.exec('BEGIN IMMEDIATE')
    try {
      if (!error && (get(work)?.revision ?? 0) !== revision)
        error = Object.assign(Error('Otra sesión cambió el trabajo. Consulta su estado'),{blocked:true})
      if (error) {
        event.result = error.blocked ? 'blocked' : 'failed'
        event.reason = error.message
      } else {
        event.result = 'ok'
        event.status = job.status
        db.prepare('INSERT OR REPLACE INTO jobs VALUES (?,?)').run(work,JSON.stringify(job))
      }
      db.prepare('INSERT INTO events(work,data) VALUES (?,?)').run(work,JSON.stringify(event))
      db.exec('COMMIT')
    } catch (e) {
      db.exec('ROLLBACK')
      throw e
    }
    return error
  }
  // Los encargos abiertos de la carpeta. No supone Git: compara con la carpeta donde se creó el trabajo.
  function context(cwd) {
    const inside = dir => typeof dir === 'string' && (cwd === dir || cwd.startsWith(dir+'/'))
    return db.prepare('SELECT data FROM jobs ORDER BY work').all().map(row=>JSON.parse(row.data))
      .filter(job => !['Done','Canceled'].includes(job.status) && (inside(job.root) || inside(job.repo?.cwd)))
      .map(job => { const {work,title,status,step,label,actions} = state(job); return {work,title,status,step,label,actions} })
  }
  // Perfil software: cierra los trabajos cuyo PR ya se mergeó o cerró, aunque el worktree no exista.
  function follow() {
    const results = []
    for (const {data} of db.prepare('SELECT data FROM jobs ORDER BY work').all()) {
      const job = JSON.parse(data)
      if (!job.code || !job.repo || !['In Progress','In Review'].includes(job.status) || current(job)?.id !== 'pr') continue
      let pr
      try { pr = prState(job) } catch (e) { results.push({work:job.work,skipped:e.message}); continue }
      if (!['MERGED','CLOSED'].includes(pr.state)) continue
      if (pr.state === 'MERGED' && (!job.commit || pr.commit !== job.commit)) {
        results.push({work:job.work,skipped:'El commit mergeado no es el revisado. Consulta el PR con sync desde el trabajo'})
        continue
      }
      const revision = job.revision ?? 0
      const event = {work:job.work,action:'sync',step:'pr',date:new Date().toISOString(),client:'cli',source:'follow',proof:{pr}}
      job.status = pr.state === 'MERGED' ? 'Done' : 'Canceled'
      job.index++
      job.revision = revision+1
      const error = save(job.work,job,event,revision)
      results.push({work:job.work,status:error ? 'blocked' : job.status,pr:pr.number})
    }
    return results
  }
  function execute(input) {
    const {work,action} = input
    requireStep(typeof work === 'string' && /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,79}$/.test(work),'ID inválido')
    requireStep(typeof action === 'string' && /^[a-z]{1,32}$/.test(action),'Acción inválida')
    const started = Date.now()
    const event = {work,action,date:new Date().toISOString(),session:process.env.CODEX_THREAD_ID ?? process.env.CLAUDE_CODE_SESSION_ID,
      client:process.env.CODEX_THREAD_ID ? 'codex' : process.env.CLAUDE_CODE_SESSION_ID ? 'claude' : 'cli', proof:{}}
    const previous = get(work)
    const revision = previous?.revision ?? 0
    event.step = previous ? current(previous)?.id ?? previous.status : 'entry'
    const advice = recommendation(home,action,event.step)
    if (advice) event.advice = advice.name
    let job, error
    try {
      job = transition(previous,input,profile,event.proof,templates)
      job.revision = revision+1
    } catch (e) { error = e }
    event.durationMs = Date.now()-started
    error = save(work,job,event,revision,error)
    if (error) {
      try { error.drafts = improve(home,history()).filter(d => d.created) }
      catch (e) { error.improvementError = e.message }
      throw error
    }
    return {...state(job),event}
  }
  return {query,execute,context,follow,templates,history,close:()=>db.close()}
}
