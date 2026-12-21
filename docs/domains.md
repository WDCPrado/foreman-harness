# Un encargo con uno o varios dominios

En Linear abre **Foreman** y elige el modelo principal. En la terminal abre `fh chat codex` o `fh chat claude`. Prueba con «Revisa el presupuesto de la clínica. Abro con 1000 CLP, entran 400 y salen 100. En una misma sala tengo citas de 09:00 a 09:30 y de 09:15 a 09:45. Calcula el cierre y revisa la agenda con las herramientas del dominio».

En el primer mensaje Foreman detecta Finanzas y Operaciones clínicas. Con las dos herramientas habilitadas el coordinador puede solicitar dos permisos separados. Si activaste [los cálculos autónomos](linear-acp.md#autonomía-de-proyecto) en ambos dominios se ejecutan directamente. El resultado esperado es un cierre de **1300 CLP** y **un par de citas solapadas**. Usa `/models` para consultar los modelos elegidos, `/status` para ver el encargo y `/new` para empezar otro. Estos comandos son opcionales.

## Qué aporta cada plantilla

| Dominio | Herramienta | Entrada de ejemplo | Límite del motor |
| --- | --- | --- | --- |
| [Software](../domains/software) | `diff-stat` | `{"patch":"@@ -1 +1 @@\n-uno\n+dos\n"}` | 2000 líneas, cabeceras incluidas |
| [Finanzas](../domains/finance) | `cash-flow` | `{"currency":"CLP","opening":1000,"entries":[400,-100]}` | 1000 movimientos |
| [Operaciones clínicas](../domains/clinical-operations) | `check-schedule` | `{"slots":[{"start":"09:00","end":"09:30"}]}` | 200 citas |
| [Investigación de IA](../domains/ai-research) | `search-papers` | `{"query":"machine learning"}` | 160 caracteres, hasta cinco publicaciones |

Las tres primeras herramientas calculan en Rust en la máquina de Foreman. El diff es un parche unificado de un solo archivo. El flujo de caja usa una moneda de tres letras mayúsculas y enteros de 64 bits en la unidad monetaria mínima. Un desbordamiento se rechaza. La agenda compara pares de citas del mismo recurso y día. Dos citas que solo comparten el instante de término e inicio son compatibles. Usa horas de 24 horas y omite nombres e identificadores.

La búsqueda envía la consulta por HTTPS a [Crossref](https://www.crossref.org/documentation/retrieve-metadata/rest-api/) para buscar en títulos. Recupera título, año, DOI y enlace de los registros completos. No descarga artículos. Comprueba la fuente antes de atribuirle un resultado. El permiso del chat muestra la consulta y el destino exactos. Usa solo términos públicos. El propio mensaje del chat llega al proveedor elegido y, si lo usas desde Linear, también pasa por ese canal.

## Instalación y permisos

```sh
fh domain init --plan '{"id":"finance"}'
fh domain init '{"id":"finance"}'
fh doctor
```

Repite con cada ID elegido. La instalación inicial deja `tools` vacío. Al actualizar solo se escriben archivos ausentes, incluso si ya editaste la guía o la política. Los dominios antiguos sin estas piezas conservan la selección general de modelos.

Para usar el ejemplo, abre la carpeta privada que devolvió el comando. Añade `"cash-flow"` a la lista `tools` de `finance/policy.json` y `"check-schedule"` a la de `clinical-operations/policy.json`. Conserva las demás propiedades y los permisos privados del archivo. Cada herramienta solo está registrada en su propio dominio. Una política puede autorizar nombres del catálogo y restringir las entradas. Las rutas, ejecutables y destinos de red se definen en el motor.

Para consultar un cálculo directamente desde una terminal de confianza, con datos ficticios y un ID nuevo, ejecuta lo siguiente.

```sh
fh execute '{"action":"create","work":"CAJA-1","title":"Flujo de caja de ejemplo"}'
fh execute '{"action":"start","work":"CAJA-1"}'
printf '%s\n' '{"work":"CAJA-1","domain":"finance","tool":"cash-flow","input":{"currency":"CLP","opening":1000,"entries":[400,-100]}}' | fh run
```

`fh run` recibe el JSON por entrada estándar. La invocación directa ejecuta la operación autorizada sin el diálogo del chat. Para `search-papers` esto implica enviar la consulta a Crossref. En chat y ACP los cálculos locales pueden ser autónomos. Para Crossref se solicita permiso por operación y se vuelve a comprobar el contexto tras recibirlo. Las solicitudes de cálculo local resumen el tipo y tamaño de los datos. El historial de la herramienta conserva la acción, el dominio, la duración y el estado. Omite los argumentos y el resultado completo.

## Cómo se elige un modelo

La [tabla general](linear-acp.md#modelos-por-tarea) define los valores base. En cada carpeta privada, `models.json` puede seleccionar otros modelos del mismo cliente para `coordinator`, `research`, `implement`, `tests` o `review`. El archivo admite las [rutas base](../src/model_route.rs). La elección del [selector de la sesión](linear-acp.md#cambiar-el-modelo-principal-en-el-mismo-chat) sustituye solo `coordinator` y deja intacto el archivo. Las plantillas incluyen estos ajustes iniciales.

| Dominio | Tarea ajustada | Codex | Claude |
| --- | --- | --- | --- |
| Software | Hereda todas | Tabla general | Tabla general |
| Finanzas | Investigación | `gpt-6.2-sol` | `sonnet` |
| Operaciones clínicas | Pruebas | `gpt-6.2-sol` | `opus` |
| Investigación de IA | Investigación | `gpt-6.3-astra` | `opus` |

Ejemplo de `models.json` en Finanzas

```json
{"codex":{"research":"gpt-6.2-sol"},"claude":{"research":"sonnet"}}
```

Si se combinan dominios, Foreman compara sus elecciones para cada tarea. Una preferencia ausente hereda el valor base. Si todos coinciden, se aplica la elección común. Si discrepan, se usa el valor base de esa tarea dentro del mismo cliente. Por ejemplo, para investigar en Finanzas y Clínicas con Claude se usa Haiku. El orden de las carpetas no influye. El coordinador decide cuándo delegar y cada delegado recibe solo su encargo. Estas asignaciones son configurables y aún requieren medición por dominio.

## Skills, controles y evaluación

- `skills/<herramienta>/SKILL.md` contiene las instrucciones locales, hasta 4 KiB. El coordinador recibe las de herramientas habilitadas en los dominios activos. Los delegados no las reciben automáticamente.
- `hooks.json` puede reducir el límite. Por ejemplo, `{"beforeTool":{"tool":"cash-flow","limit":100}}` admite hasta 100 movimientos. Con `{}` rige el máximo del motor. Un límite inválido bloquea la operación. Este control es declarativo y no ejecuta scripts.
- `evals.json` admite entre 2 y 128 casos ficticios. Incluye al menos un objeto `{"input":{...},"expect":{...}}` con la salida exacta y uno `{"input":{...},"reject":true}` que debe rechazarse. La [muestra de Crossref](../domains/ai-research/evals.json) aporta `response` junto a `input` para probar el procesamiento sin red. El comando de ejecución rechaza respuestas simuladas.

`fh eval` y `fh eval --weekly` comparten las comprobaciones. En `domainChecks` se comprueba que se puedan leer las instrucciones y validar los controles, las asignaciones y la estructura de los casos. En `tools` se comparan los resultados de las herramientas autorizadas con las salidas esperadas. Si falla un dominio, revisa su fila antes de cambiarlo. Las cuatro pruebas de dominio se ejecutan sin modelos ni consultas externas. Si autorizaste `count-bytes`, su comprobación independiente sí usa el [gateway local de OpenShell](openshell.md).

Los resultados de las pruebas con modelos aparecen en [otra sección del informe](evals.md). Requieren registrar los casos con `fh eval --trial`.

## Contexto por carpeta

En el directorio privado de Foreman, cada carpeta de contexto describe su tema y enlaza a sus hijas. Un proyecto puede tener varios repositorios. Cada proceso vive en su propia carpeta.

```text
INDEX.md
general/INDEX.md
domains/
  INDEX.md
  software/
    INDEX.md
    GUIDE.md
    proyectos/
      INDEX.md
      demo/
        INDEX.md
        pagos/
          INDEX.md
          devoluciones/
            INDEX.md
            assets/ejemplo.json
```

Escribe en cada nivel lo que comparten sus hijos. El índice del proyecto puede apuntar al README, las pruebas y el flujo de entrega que ya existen en el repo. Añade un `INDEX.md` o `GUIDE.md` a cada carpeta que deba ser visible. Usa nombres con letras minúsculas, números y guiones. `fh domain index` reconstruye los enlaces entre marcadores y conserva tus notas fuera del bloque. La instalación del dominio y la revisión semanal también actualizan los índices. `general/` es un mapa opcional de consulta local.

```sh
fh domain index
fh context '{"work":"DEMO-1","path":"software/proyectos/demo/pagos/devoluciones"}'
```

El encargo debe tener asignado Software. Si conoces la ruta puedes pedirla completa en una sola consulta. Recibes las guías y el texto manual de los índices de esa rama, con enlaces a los hijos y recursos del último nivel. Los archivos adjuntos, la memoria privada y las ramas hermanas quedan fuera. El límite de la rama es 12 niveles y 64 KiB de texto.

Cada cliente recibe la regla de navegación. En una sesión nativa la herramienta `software_guide` acepta `{}` para orientarse o `{"path":"software/proyectos/demo/pagos"}` para abrir una rama. El hook reconoce una ruta al comienzo del mensaje en un dominio asignado. Mencionar una carpeta dentro del pedido no selecciona esa rama. Las guías pueden llegar al proveedor del modelo. Mantén los datos privados en la memoria con sus permisos.

### Guardar en la carpeta que corresponde

Usa la carpeta más específica que comparten los casos afectados. Una convención de todos los proyectos pertenece a Software. Una decisión sobre devoluciones de Demo va en su flujo. Lee primero esa memoria y propón solo lo que cambió y por qué.

```sh
fh memory read '{"work":"DEMO-1","domain":"software","path":"software/proyectos/demo/pagos/devoluciones"}'
printf '%s\n' '{"work":"DEMO-1","domain":"software","path":"software/proyectos/demo/pagos/devoluciones","note":"Reutilizar el identificador de devolución al reintentar para evitar cobros duplicados."}' | fh memory propose
fh memory approve '{"work":"DEMO-1","domain":"software","id":"ID_DEVUELTO"}'
```

En el chat, `software_memory-read` y `software_memory-propose` aceptan el mismo `path`. El encargo aporta el dominio y el trabajo. Solo se admiten carpetas que ya se pueden consultar con la guía. En `software/proyectos` se exige el identificador del proyecto autorizado para el repositorio activo y acceso a `project-note`. La ruta forma parte de la propuesta y se valida otra vez al aprobarla.

La primera aprobación crea `MEMORY.md` privado (0600) en esa carpeta. Repetir la nota exacta en la misma rama conserva una sola entrada. Los índices y las guías permanecen separados de la memoria. Omitir `path` o dar solo el dominio conserva el destino histórico `brain/MEMORY.md` del dominio. La memoria general sigue siendo de solo lectura para estas herramientas.
