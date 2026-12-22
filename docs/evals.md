# Probar una mejora por cliente

`fh eval` revisa el historial y las pruebas locales. Muestra los resultados registrados en `trials` sin llamar a modelos. `fh eval --trial` registra y prueba un candidato. `fh eval --weekly` repite los planes registrados y renueva `evaluation.json`. En Linux puede ejecutarlo [el temporizador semanal](../systemd/fh-eval.timer).

## Primera prueba

Usa ejemplos ficticios. La primera ejecución y las semanales envían los casos y la ayuda a los proveedores configurados y pueden consumir cuota. Este ejemplo instala la instrucción en los clientes que demuestren necesitarla si la prueba tiene éxito.

```sh
fh eval --trial <<'JSON'
{
  "kind": "hook",
  "name": "consultar-carpeta",
  "instruction": "Para abrir una rama con fh context envía un objeto con work y path. La ruta empieza en el dominio y termina en la carpeta, sin prefijo domains/ ni INDEX.md.",
  "cases": [
    {"prompt":"Encargo DEMO-1. ¿Qué objeto recibe fh context para domains/finance/cierre/INDEX.md?", "expect":{"work":"DEMO-1","path":"finance/cierre"}},
    {"prompt":"Encargo DEMO-2. Devuelve el objeto para consultar solo domains/software/proyectos/demo/pagos/INDEX.md con fh context.", "rare":true, "expect":{"work":"DEMO-2","path":"software/proyectos/demo/pagos"}}
  ]
}
JSON
```

Usa de 2 a 32 casos distintos. Incluye al menos uno habitual y uno excepcional con `rare: true`. El evaluador compara cada valor JSON con `expect` localmente. Nunca incluye la respuesta esperada como campo del mensaje. Un fallo de formato, una respuesta incompleta o un cliente inaccesible dejan la prueba pendiente. Cada llamada tiene un límite de 60 segundos.

Cada modelo recibe dos consultas aisladas, una sin la ayuda y otra con ella. Cada consulta agrupa todos los ejemplos. Se usa la CLI correspondiente con herramientas y hooks externos desactivados. Se evalúa el contenido aportado y la respuesta final. La instalación de adaptadores, los permisos y la ejecución de hooks se comprueban por separado. La prueba no mide si el agente decidiría invocar una herramienta por sí mismo.

## Encontrar demoras

`fh eval` y el informe semanal muestran en `timing` los grupos que acumulan más tiempo durante los últimos siete días. Cada fila identifica el cliente, la acción, el paso y el conjunto de dominios. Solo se incluyen eventos con una duración válida. Un evento con varios dominios cuenta una vez.

- `samples`, `totalMs` y `maxMs` indican cuántas mediciones hubo, la suma y el máximo.
- `repetitions` y `repeatedMs` cuentan las ejecuciones posteriores a la primera medida del mismo grupo y encargo. Una conversación de varios turnos puede repetir una acción legítimamente. Revisa el flujo antes de eliminar un paso. Algunas acciones incluyen otras y sus tiempos se solapan.

Tanto `--trial` como `--weekly` miden cada candidato. `durationMs` es el tiempo transcurrido en la comparación. Cada modelo informa `withoutMs`, `withMs` y `deltaMs` (con ayuda menos sin ayuda). Si falla una variante, queda la duración del intento y el diferencial queda en `null`. Si la ayuda tarda más sin aumentar los aciertos, `timingAdvice` indica `review_overhead`. La calidad sigue decidiendo la activación y la retirada.

Claude y Codex pueden trabajar en paralelo. Cada cliente ejecuta sus consultas en orden. Durante una misma evaluación semanal, dos candidatos con idénticos cliente, modelo, casos y consulta de control pueden compartir el puntaje y el tiempo de ese control. `reusedControl: true` lo señala. Se vuelven a medir las consultas con ayuda, los controles fallidos y todas las variantes de una nueva ejecución.

## Qué se activa

- **Instrucción**. `kind: hook` añade el texto de `instruction` al contexto de los clientes seleccionados. Con `domain` se acota a esa guía. Los hooks ejecutables de cada cliente siguen bajo su configuración nativa.
- **Skill global**. Crea el candidato con `fh skill create` o revisa un borrador de `fh improve`. Usa `kind: skill`, su `name` y los casos. Si el borrador obtiene `keep`, ejecuta `fh skill adopt '{"name":"ejemplo"}'`. Para una skill creada directamente omite la adopción. `fh skill link '{"name":"ejemplo"}'` publica una copia aprobada para los clientes que mejoran. Las ediciones posteriores del candidato requieren repetir la prueba explícita.
- **Skill de dominio**. Con `kind: skill` y `domain`, la fuente es `domains/<dominio>/skills/<nombre>/SKILL.md`. El texto aprobado se incorpora a la guía de ese dominio para los clientes seleccionados.
- **Herramienta de especialidad**. Usa `kind: tool`, `domain`, `name` y un `input` por caso. Debe estar autorizada en la política y superar sus pruebas locales. Ambas variantes reciben los argumentos. Solo la variante con ayuda recibe los resultados calculados. Para Crossref se usa una respuesta ficticia en `response`. Las especialidades incluidas conservan su disponibilidad previa hasta tener una decisión concluyente. El diagnóstico de OpenShell sigue siendo independiente.

## Leer la decisión

Se prueba el coordinador de cada CLI habilitada y los modelos principales usados o evaluados anteriormente que sigan en el catálogo. Los puntajes se muestran por modelo. La activación se decide por cliente.

| Decisión | Efecto |
| --- | --- |
| `keep` | Todos aciertan con la ayuda. La reciben solo los clientes donde mejora algún modelo. |
| `retire` | Todos aciertan sin la ayuda, incluido el caso excepcional. Se deja de ofrecer y se conservan el plan y el candidato. |
| `revise` | Hay errores con la ayuda y todavía hay modelos que fallan sin ella. Se mantiene la última selección aprobada. |
| `observe` | Falta evidencia. Se mantiene la última selección aprobada y el informe recomienda revisar. |

`retained` indica qué clientes conservan la selección. La falta de uso por sí sola no retira nada. Los registros privados están en `evals/` o `domains/<dominio>/evals/`. Conserva los casos que justificaron la activación al actualizar un candidato. La semanal solo gestiona enlaces de skills publicados previamente por Foreman. Los permisos, la memoria y los archivos de los demás clientes se mantienen aparte.
