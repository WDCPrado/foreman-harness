# Foreman en Linear y en la terminal

Elige la entrada por encargo. Para conversar con el motor en la terminal ejecuta `fh chat codex` o `fh chat claude` desde la carpeta del proyecto. En [Linear Workbench](https://linear.app/docs/workbench) selecciona el agente local **foreman** una vez registrado. En ambos casos Foreman recibe el pedido antes de llamar al cliente. Los comandos `claude` y `codex` siguen abriendo sus interfaces normales, con sus propios permisos.

## Registrar el agente local una vez

1. Configura [Foreman](../README.md#instalación) en la misma cuenta Linux que ejecuta el trabajador local. Comprueba `fh doctor` y prueba `fh chat` con `/status`. Deja el PC conectado. El servidor `fh acp` se inicia bajo demanda por entrada y salida estándar. No necesita un puerto público.
2. Ejecuta `fh linear agent` para imprimir el fragmento. En `~/.linear/local-coding-worker/config.json` añade **solo la propiedad `foreman` dentro de `targets`**. Si no hay `targets`, añade ese objeto. Conserva el resto del archivo y los demás agentes. El trabajador reserva la elección de ejecutables al usuario. Foreman no abre ni modifica ese archivo.
3. El trabajador recarga los cambios válidos. En una sesión **nueva** de Workbench elige Code → Local → tu máquina → repositorio → **foreman**. Empieza por la rama predeterminada o una referencia en la que confíes. Puedes continuar desde el teléfono en Workbench.

```json
{
  "targets": {
    "foreman": {
      "backend": "acp",
      "executable": "~/.local/bin/fh",
      "args": ["acp"]
    }
  }
}
```

Si seleccionas directamente Codex o Claude en Linear, el agente puede invocar el CLI de Foreman, pero conserva sus propias herramientas. `fh linear` sin `agent` sigue preparando datos de tarjetas. El agente ACP carece de permisos para publicar tarjetas o enviar cambios a GitHub.

### Si solo aparecen Codex y Claude

El equipo puede figurar como conectado aunque Linear haya omitido un agente. Al iniciar ACP, Linear comprueba que el agente declare soporte para MCP por HTTP (`agentCapabilities.mcpCapabilities.http`). Asegúrate de que el ejecutable registrado sea la versión actual de Foreman y de que el perfil tenga al menos un cliente habilitado. Vuelve a abrir el selector en una sesión nueva tras actualizar el catálogo del trabajador.

Para descubrir modelos, Foreman lee solo los clientes del perfil. En una conversación ACP, `/mcp` muestra los servidores locales compatibles que Linear adjuntó a esa sesión. Con `/mcp linear` o `/mcp linear_workbench` puedes comprobar la conexión. Previa autorización por única vez, Foreman inicia MCP y cuenta las herramientas de la primera página de `tools/list`. Rechazar o cancelar la autorización evita la conexión.

Solo se admiten los dos nombres reservados, por HTTP en `127.0.0.1` con autenticación Bearer, sin proxy ni redirecciones. El motor conserva los datos de conexión en memoria durante la sesión. No entrega el catálogo ni las credenciales al modelo, no ejecuta herramientas MCP y descarta los servidores externos y las órdenes de inicio que pueda adjuntar el cliente.

## Comprobar el recorrido

Escribe cada línea en un mensaje aparte. Las dos primeras consultas se resuelven en la máquina sin iniciar inferencia.

```text
/status
/route Revisar el presupuesto de la clínica
/new finance clinical-operations
¿Qué datos ficticios necesitarías para preparar ese presupuesto?
/status
/model claude
/status
```

- `/route` permite previsualizar los dominios. `/new` inicia otro encargo al recibir el siguiente mensaje. Si omites los dominios, el motor los elige a partir de ese mensaje. Si no hay coincidencias, trabaja sin herramientas de dominio. El alcance se mantiene hasta cambiar de trabajo. Al cambiarlo se descartan la conversación y las lecturas anteriores.
- `/status` muestra ID, cliente, etapa y dominios. `/work ID` recupera un trabajo activo de la misma carpeta. Si registró un worktree, hay que abrirlo allí. El ID recupera el estado del trabajo. El contenido del chat anterior no se reconstruye.
- `/model codex` y `/model claude` seleccionan uno de los clientes habilitados en el perfil. Se usa el modelo predeterminado del cliente en un entorno limpio. Cambiar de cliente descarta el intercambio previo. En ACP también se ofrece el selector `model`. No se crean subagentes automáticos.
- `/complete evidencia` avanza un paso manual de un encargo creado desde el chat. La evidencia se guarda en el historial local. Un trabajo registrado por otro flujo mantiene sus comprobaciones originales. El modelo no puede confirmar pasos. `/help` muestra los comandos y `/exit` cierra la terminal.

## Qué puede ejecutar

1. Foreman abre un trabajo privado con un ID generado, lee solo las guías asignadas y construye un catálogo según la etapa, el perfil y cada `policy.json`. Por turno comparte con el cliente elegido el pedido, esas guías, el intercambio anterior si cabe en 16 KiB y los resultados autorizados del turno. Un pedido admite hasta 64 KiB y un turno hasta seis llamadas. Un rechazo detiene la operación.
2. El modelo devuelve texto o solicita una operación estructurada. Los procesos de inferencia en Linux usan Bubblewrap, un directorio de trabajo vacío, un entorno limpio y el archivo de sesión del cliente seleccionado montado en solo lectura. No reciben el repositorio, el cerebro ni la configuración de los asistentes. Se conserva la red del host para poder contactar al proveedor. El aislamiento de archivos no limita la red a destinos concretos.
3. Solo el motor ejecuta las operaciones del catálogo. Solicita permiso por operación con [ACP v1](https://agentclientprotocol.com/protocol/v1/tool-calls) o mediante un código de confirmación en la terminal. El cliente ACP decide cómo resuelve la solicitud. Un permiso del host no acredita presencia humana. Ante rechazo, falta de respuesta durante 120 segundos o entrada de terminal redirigida, la operación queda denegada. Se revalidan cliente, trabajo y política al volver. Si cancelas durante la preparación de una escritura, Foreman descarta el temporal. Si la publicación ya empezó, puede completarse. En ese caso el chat avisa qué se guardó antes de cerrar el turno.
4. `memory-read` envía el índice de un dominio al proveedor elegido. `memory-propose` deja una propuesta local, pendiente de aprobación por separado. `count-bytes` requiere estar autorizado en `tools` y se ejecuta con [NVIDIA OpenShell](openshell.md). Las operaciones de archivos se ejecutan en Rust sobre la carpeta del proyecto. El modelo no obtiene una shell ni servidores MCP del host.
5. Los eventos de inferencia y herramientas registran canal, cliente, trabajo, etapa, dominios, resultado y duración. No contienen preguntas, respuestas, contenido de archivos o notas. `fh query` consulta el historial y `fh eval` agrega los resultados. Una respuesta entregada indica éxito de ejecución. La calidad de la respuesta requiere una comprobación independiente.

### Requisitos de los clientes

La integración inicial usa las rutas de Arch Linux `/usr/bin/bwrap`, `/usr/lib/openai-codex/bin/codex` y `/usr/lib/claude-code/claude`. Se necesita el cliente elegido, con sesión iniciada en `~/.codex/auth.json` o `~/.claude/.credentials.json` y archivos privados del usuario. Si la sesión caducó, vuelve a iniciar sesión desde el cliente directo. No pases tokens por el chat. El motor falla si no puede aislar el proceso o si el cliente intenta devolver eventos de herramientas no admitidos. No utiliza ejecutables elegidos por el proyecto.

### Archivos de software

El permiso `projectTools` es opcional, independiente de `tools` y vacío por defecto. En `domains/software/policy.json` dentro de los datos privados, añade solo los nombres necesarios. Conserva las demás propiedades.

```json
"projectTools": ["list-files", "read-file", "write-file"]
```

`list-files` lista un nivel. `read-file` y `write-file` admiten texto UTF-8 de hasta 64 KiB. El motor exige una raíz de repositorio Git, comprueba rutas relativas, rechaza enlaces y excluye nombres sensibles y archivos ocultos. Los filtros son preventivos y no reconocen todos los secretos. Autoriza solo contenido que puedas compartir con el cliente elegido. Las vistas previas y respuestas del chat también pasan por Linear si usas ese canal.

`write-file` está disponible en `red`, `implement` e `implementar`. Para reemplazar, el motor exige el hash de una lectura de esa versión en la sesión. Para crear, exige una base nula y un destino libre. Las escrituras externas simultáneas no forman una transacción con Foreman. Evita editores concurrentes y revisa el resultado antes de confirmar la etapa.

En Linux, el reemplazo usa intercambio atómico y conserva la versión desplazada en `recovery/` dentro de los datos privados, fuera de Git. El destino y esa carpeta deben compartir sistema de archivos. Si falla la verificación después del intercambio, el chat avisa que hubo una escritura y el historial registra `result = failed` y `effect = applied_unverified` en la operación y en el turno. Revisa ambas versiones antes de volver a editar. No se sobrescribe automáticamente una tercera edición para revertir. El usuario controla cuándo borrar las copias de recuperación. Se rechaza editar archivos con ACL o atributos extendidos que el motor no pueda preservar.

## Elección de modelos para tareas futuras

La versión actual permite elegir cliente por sesión y cambiarlo manualmente. Para distribuir subtareas, la política del dominio tendría que acotar primero los datos, herramientas y proveedores permitidos. Después vendría la selección por tarea. Un coordinador fiable podría encargar una revisión complicada a un especialista de mayor capacidad y reservar los cálculos exactos para código determinista.

Como referencia inicial, [SWE-bench](https://www.swebench.com/) evalúa resolución de incidencias de software, [τ²-bench](https://github.com/sierra-research/tau2-bench) evalúa interacción con usuarios y herramientas, y [BrowseComp](https://openai.com/index/browsecomp/) mide búsqueda de información difícil de encontrar. La elección final debe validarse con las mismas herramientas y casos del dominio, datos ficticios, pruebas reservadas, éxito verificado al primer intento, tiempo y coste. Un modelo que incumple un límite de acceso queda fuera aunque sea rápido. Para flujos clínicos o financieros conviene usar casos locales con resultados esperados y sin datos personales.
