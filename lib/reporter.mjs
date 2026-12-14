import { resolve } from 'node:path'

// Solo salen los totales y las causas de fallo, sin volcar el contenido de las pruebas.
export default async function* report(stream) {
  let assertions = 0, empty = false
  for await (const {type,data} of stream) {
    if (type === 'test:fail' && data.details.error?.cause?.code === 'ERR_ASSERTION') assertions++
    if (type === 'test:pass' && data.file && resolve(data.name) === data.file && data.column === 1) empty = true
    if (type === 'test:summary' && !data.file)
      yield '\nFH_RESULT ' + JSON.stringify({...data.counts, assertions, empty}) + '\n'
  }
}
