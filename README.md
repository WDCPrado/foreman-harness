# Foreman Harness

Foreman convierte la forma de trabajar de una persona en una secuencia de etapas. La entrevista, la memoria, las plantillas, los trabajos y las skills son locales. Dos asistentes que usan el mismo perfil pueden retomar un encargo por ID.

Foreman está probado en Linux. [Buscamos contribuciones para Windows y macOS](#contribuir-al-soporte-de-windows-y-macos).

## Instalación

Copia este prompt en Codex o Claude Code con acceso a tu terminal.

```text
Instala Foreman Harness desde https://github.com/WDCPrado/foreman-harness.git
en Linux con Git y Node.js 24 o superior. Reutiliza el clon si ya existe.
Si falta, clónalo en una carpeta permanente de mi usuario. Trabaja desde ahí.

Ejecuta node bin/fh.mjs setup --plan. Si ya tengo perfil, conserva mis
respuestas y usa node bin/fh.mjs setup para reparar la instalación.
Si aparece interview: true, inicia la entrevista con node bin/fh.mjs setup --next
y envía {"answers":[]} por stdin. Hazme una pregunta por vez, con su valor
predeterminado. Agrega cada respuesta de texto a answers y repite --next.
Usa "" para aceptar un valor propuesto. Respeta mi elección de Obsidian.

Cuando ready sea true, pasa solo el objeto profile por stdin a
node bin/fh.mjs setup --plan --json. Muéstrame el resumen y el plan.
Tras mi confirmación, aplica ese mismo objeto con node bin/fh.mjs setup --json.
Mantén mi perfil y mi memoria fuera de Git. No incluyas credenciales.

Verifica con node bin/fh.mjs doctor. Explica las advertencias y cualquier
paso pendiente. Muéstrame cómo arrancar mi primer encargo desde el chat.
```

### Instalación manual

Desde el clon de Git o el paquete extraído, en Linux con Node.js 24 o superior, ejecuta lo siguiente.

```sh
node bin/fh.mjs setup
node bin/fh.mjs doctor
```

Conserva la carpeta de instalación. `setup` enlaza `~/.local/bin/fh`. Si esa carpeta falta en el PATH, puedes usar `~/.local/bin/fh` o `node bin/fh.mjs`. El núcleo usa la biblioteca estándar de Node. En el clon puedes ejecutar `pnpm test` y `pnpm pack`.

### Qué hace el instalador

La entrevista pregunta por tu nombre, profesión, trabajo, herramientas, entregables, etapas, revisión y preferencias. Elige qué asistentes usar y cómo ver la memoria. En la terminal puedes interrumpir y retomar la entrevista. El chat usa las mismas preguntas mediante `setup --next` y conserva las respuestas en la conversación. Los datos que compartas con un agente entran en su contexto.

| Comando | Resultado |
| --- | --- |
| `fh setup --plan` | Anticipa los pasos sin escribir ni lanzar otros programas. Si falta el perfil, indica que hace falta la entrevista. |
| `fh setup` | Configura o repara el comando, los índices locales y los enlaces de la skill `foreman` en los clientes elegidos. Reutiliza el perfil guardado. |
| `fh setup --json` | Recibe un perfil confirmado por stdin. Agrega `--plan` para simularlo o `--edit` para reemplazar un perfil distinto. |
| `fh profile` | Muestra el perfil privado. Cada trabajo conserva las etapas con las que se creó. |
| `fh doctor` | Comprueba el entorno, el comando, el perfil, la memoria, los clientes y Obsidian sin realizar cambios. |

El plan marca como `pending` la comprobación de Obsidian cuando lo eliges. El instalador y el diagnóstico informan `ok`, `skipped`, `warning` o `failed` por paso. Ante un fallo, el proceso sale con código 1. Los pasos aplicados quedan en `setup.jsonl` dentro del directorio privado, solo con fecha, paso y estado. Si algo falla, corrige la causa y repite `setup`. Se conservan las notas y los archivos ajenos. Los enlaces de Codex y Claude Code se usan en sesiones nuevas.

### Obsidian en Linux

Puedes elegir durante la entrevista o cambiar únicamente esta preferencia después.

- `fh setup --obsidian none` deja la memoria en Markdown. Es el valor inicial y el de los perfiles anteriores. Conserva cualquier instalación y registro previo.
- `fh setup --obsidian existing` busca el ejecutable en el PATH y después la aplicación Flatpak. Si la encuentra, registra la carpeta del brain como bóveda.
- `fh setup --obsidian install` hace lo mismo y, si falta la aplicación, instala `md.obsidian.Obsidian` para tu usuario. Requiere Flatpak con el remoto `flathub` de usuario ya configurado. El [paquete de Flathub](https://obsidian.md/download) lo mantiene la comunidad.

Cierra Obsidian antes de registrar una bóveda nueva. Foreman comprueba el acceso de [Flatpak](https://docs.flatpak.org/en/latest/flatpak-command-reference.html) a la carpeta. Si falta, informa el permiso concreto en `retry` para que puedas revisarlo. Vuelve a ejecutar `fh setup` tras resolver el aviso.

Foreman conserva las otras bóvedas y guarda una copia del registro existente antes de cambiarlo. Usa `obsidian.json` en la [configuración global de Obsidian](https://obsidian.md/help/data-storage). Ese formato interno puede cambiar. El instalador no abre la aplicación. Al abrirla, elige la bóveda del brain y entra en `MEMORY.md`.

## Un encargo de diseño

Ejemplo con un perfil que tiene una etapa llamada «Bocetar». Al crear una plantilla, cada paso puede referenciar un ID de tu perfil o definir una etapa propia. Una plantilla nueva recibe otro nombre si cambia el contenido.

```sh
fh workflow add '{"name":"impresion","steps":["bocetar",{"label":"Entregar","tools":["PDF"],"extensions":["pdf"]}]}'
fh workflow list
fh execute '{"work":"P-1","action":"create","title":"Cartel","workflow":"impresion"}'
fh execute '{"work":"P-1","action":"start"}'
fh query '{"work":"P-1"}'
fh execute '{"work":"P-1","action":"complete","step":"bocetar","evidence":"Boceto aprobado en la revisión 2"}'
fh execute '{"work":"P-1","action":"artifact","step":"entregar","file":"cartel.pdf"}'
```

Ejecuta el último paso cuando exista un PDF bajo la carpeta donde creaste el encargo. Se comprueban ubicación, extensión y tamaño. El historial guarda el SHA-256 y el tamaño. La revisión visual sigue a cargo de una persona. El cierre local no envía archivos al cliente.

## Uso desde agentes

`fh help` detalla las acciones. Los comandos admiten un objeto JSON por stdin, recomendado para datos privados. Las herramientas por etapa orientan al agente y Foreman valida cada acción del flujo al ejecutarla. Las consultas devuelven JSON por stdout. Revisa también el código de salida y los errores en stderr. Evita secretos y datos de clientes en entradas, títulos y notas.

- `fh query '{}'` lista los trabajos. Con `work` muestra estado, etapa, herramientas, acciones disponibles, sugerencias e historial. Cada ID debe ser único en el perfil.
- `fh execute` valida la transición y registra resultado, duración, sesión cuando se conoce y evidencia. Las notas humanas se identifican como declaradas. Una acción fuera de orden se registra como bloqueada. Una segunda sesión que modifica el mismo trabajo obliga a consultar de nuevo.
- `decision` y `block` registran contexto sin avanzar. `reopen` permite volver a un paso anterior antes del cierre. Incluye `step`, `to` y `evidence`.
- `fh hook` recuerda en cada mensaje los encargos abiertos de la carpeta actual, con su etapa y acciones, o pide registrar el pedido si no hay ninguno. No necesita Git: compara con la carpeta donde se creó el encargo. Regístralo como hook `UserPromptSubmit` con `fh hook` en Claude Code y con `fh hook --codex` en Codex. Ante cualquier error no imprime nada y no bloquea al cliente.
- El uso de herramientas externas fuera de Foreman sigue sujeto a los permisos y hooks de cada cliente. Este CLI no intercepta llamadas MCP ni instala servicios.

## Software opcional

Un perfil `software` puede escoger en `create` un `code` de A a G en lugar de su plantilla general. A es un ajuste pequeño, B un bug, C reglas, D y E cambios de pantalla, F una funcionalidad completa y G investigación. G no requiere PR. Los casos A–F observan el trabajo y el PR existentes.

1. Desde la raíz del proyecto, si hay `linear.json` con `team` y `project`, busca la tarjeta antes de crear. `fh linear` recibe `action:create`, `title`, `description`, `type` y `criteria` (2–5 textos) y prepara los argumentos de `save_issue` en Todo. Para iniciar recibe `action:start`, `work` y la lectura pendiente en `card`. Usa el conector autenticado para enviar los argumentos y releer. Pasa los campos `id`, `team`, `project` y `status` de esa lectura en `card` a cada `fh execute`. El CLI valida la concordancia de los campos aportados. El conector sigue siendo responsable de la autenticidad de la lectura.
2. El agente prepara el entorno. Ejecuta `workspace` dentro de la rama terminada en el ID en minúsculas y adjunta evidencia del entorno. La base predeterminada es `origin/development`. Foreman comprueba la rama y registra el ancestro común.
3. En B, C y F, usa `test` con `files` para las etapas `red` y `tests`. Solo para proyectos de confianza con pruebas de `node:test` compatibles con `--test-isolation=none`. Una aserción fallida permite avanzar en rojo. Un fallo de arranque, una prueba omitida o un archivo vacío requieren revisión. En verde incluye los archivos de la etapa roja. Se registra una huella de los cambios respecto de la base, incluidos archivos nuevos sin ignorar.
4. El contrato, la implementación y la revisión se documentan con `complete` y `evidence`. Tras la revisión, el agente publica por el flujo del proyecto. `sync` usa `gh` autenticado para consultar la rama, base, commit, referencia Closes y checks. El merge o cierre de GitHub determina el resultado. Linear mantiene sus automatizaciones de In Review y Done. `fh sync`, sin argumentos, cierra como Done o Canceled los trabajos cuyo PR ya se mergeó o cerró, aunque el worktree ya no exista. Puedes ejecutarlo con un timer.

## Memoria y mejora

El directorio privado predeterminado es `~/.local/share/foreman-harness`, o `$XDG_DATA_HOME/foreman-harness`. Puedes elegir otro directorio dedicado fuera de Git con `FH_HOME` absoluto. Usa permisos 0700 para la carpeta y 0600 para archivos de datos. El índice `brain/MEMORY.md` enlaza cinco secciones con sus propios índices. Las carpetas son `contextos`, `proyectos`, `decisiones`, `tecnicas` y `forma-de-trabajo`.

```sh
fh remember '{"section":"decisiones","title":"Formato de entrega","note":"Entregar el cartel en PDF."}'
fh brain check
```

Con `section` o `title`, Foreman crea una nota fechada y la enlaza desde la sección. Con solo `note` agrega una línea al índice principal. `fh brain check` detecta índices ausentes, enlaces rotos y notas sin enlazar. Una nota suelta genera un aviso en `doctor` y se conserva al reinstalar.

Si seleccionas un brain externo con `brainPath`, su índice queda conectado para lectura y sigue utilizando su propio mecanismo de guardado. En ese caso `fh brain check` verifica solo la presencia de `MEMORY.md`. Ningún comando del núcleo publica memoria.

```sh
fh skill create '{"name":"revisar-cartel","description":"Revisar artes finales antes de imprimir un cartel.","steps":["Compara el tamaño con la orden.","Verifica el sangrado y las fuentes."]}'
fh skill link '{"name":"revisar-cartel"}'
fh improve
```

Una misma acción bloqueada o fallida en la misma etapa de dos trabajos distintos genera una propuesta local. En la siguiente consulta del paso aparece una pauta preventiva. La siguiente ejecución registra la sugerencia disponible y el resultado. Las propuestas usan instrucciones predefinidas, sin copiar los errores. Lee el archivo indicado por `fh improve` antes de usar `fh skill adopt` con su `name`. El enlace a los clientes se pide por separado con `fh skill link`. Las skills existentes se conservan.

## Contribuir al soporte de Windows y macOS

Hay dos adaptaciones pendientes. Puedes elegir una y abrir un [pull request a `main`](https://github.com/WDCPrado/foreman-harness/compare). Si encuentras algo que ya funciona, incluye la prueba que lo demuestra.

- [ ] **Windows nativo.** Haz que `fh` se pueda ejecutar desde PowerShell sin depender de WSL. Revisa las rutas con espacios, los permisos del directorio privado y los enlaces de las skills.
- [ ] **macOS.** Comprueba la instalación desde una sesión nueva de zsh. Revisa que `fh` esté en el PATH y que funcionen las rutas de datos, los permisos y los enlaces de las skills.

Para empezar, consulta [el instalador](lib/setup.mjs), [Obsidian](lib/obsidian.mjs), [el almacenamiento](lib/private.mjs), [los enlaces de las skills](lib/skills.mjs) y [el CLI](bin/fh.mjs).

### Cómo probar la adaptación

1. Instala Foreman en el sistema elegido con un perfil de prueba. Ejecuta `fh setup` y `fh doctor`.
2. Abre otra terminal, crea un trabajo con `fh execute` y recupera su estado con `fh query`. Repite la instalación y comprueba que conserva el perfil y el historial.
3. Verifica que la memoria quede fuera de Git y que el asistente elegido reconozca la skill `foreman`.
4. Ejecuta `pnpm test` y actualiza el prompt y las instrucciones de instalación para esa plataforma.

Incluye en el PR las versiones del sistema y de Node.js, la terminal y el asistente que usaste, los resultados de las pruebas y cualquier limitación pendiente. Omite los datos de tu perfil y de tu memoria.
