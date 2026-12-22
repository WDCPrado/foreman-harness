//! FH-031/FH-032/FH-033/FH-034. El turno conserva los bloques originales. Cambiar de modelo
//! entrega contexto público del mismo chat una sola vez; /new lo descarta.
//! Otro chat sigue aislado. Adaptador ausente → fallo visible sin sustitución.
#![cfg(target_os = "linux")]

use serde_json::{json, Value};
use std::{
    ffi::CString,
    fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::TcpListener,
    os::{fd::FromRawFd, unix::fs::PermissionsExt},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

fn restricciones_turno(sid: &str, esperados: &[Value], avisos: &[Value]) -> Vec<&'static str> {
    let mut fallos = vec![];
    if avisos.iter().any(|v| {
        v["jsonrpc"] != "2.0"
            || v["method"] != "session/update"
            || v["params"]["sessionId"] != sid
            || v.get("id").is_some()
    }) {
        fallos.push("Cada aviso pertenece a la sesión de Foreman");
    }
    if avisos.iter().map(|v| &v["params"]["update"]).ne(esperados) {
        fallos.push("Cada evento llega intacto, una sola vez y en orden");
    }
    fallos
}

#[test]
fn modelo_del_turno_nativo_conserva_la_sesion_y_la_secuencia_publica() {
    let a = json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hola"}});
    let b = json!({"sessionUpdate":"usage_update","used":17,"size":128});
    let primero =
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fh","update":a}});
    let ultimo =
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fh","update":b}});
    let eventos = [a, b];
    let avisos = [primero.clone(), ultimo.clone()];
    assert!(restricciones_turno("fh", &eventos, &avisos).is_empty());
    assert_eq!(
        restricciones_turno("otra", &eventos, &avisos),
        ["Cada aviso pertenece a la sesión de Foreman"]
    );
    for incorrectos in [
        vec![ultimo.clone(), primero.clone()],
        vec![primero.clone(), primero, ultimo],
    ] {
        assert_eq!(
            restricciones_turno("fh", &eventos, &incorrectos),
            ["Cada evento llega intacto, una sola vez y en orden"]
        );
    }
}

const CODEX: (&str, &str) = ("codex-acp", "codex");
const CLAUDE: (&str, &str) = ("claude-agent-acp", "claude");
const PREGUNTA_REAL_FH034: &str = "¿Cómo recupero el contexto público al cambiar de modelo en Linear, conservando el café, el cafe\u{301}, 私 y la brújula 🧭 hasta este final exacto de mi pregunta?";

fn id_actual(id: &str) -> &str {
    match id {
        "codex" => "codex:gpt-6.3-astra",
        "claude" => "claude:opus",
        _ => id,
    }
}

fn modelo_actual(opciones: &Value) -> &Value {
    &opciones["configOptions"]
        .as_array()
        .expect("El selector debe ofrecer opciones")
        .iter()
        .find(|o| o["id"] == "model")
        .expect("Debe existir el selector de modelo")["currentValue"]
}

// El eco vuelve únicamente por ACP. No se abre un canal de escritura hacia el host.
const ADAPTADOR: &str = r#"#!/usr/bin/python3
import os, json, sys
assert not os.path.exists("/proc/self/fd/91")
from pathlib import Path
cliente = CLIENTE
host = Path(CASA)
pregunta_fh034 = __PREGUNTA_REAL_FH034__
# Nunca consultar credenciales del HOME del usuario; solo fixture o sandbox legado.
assert Path.home() in (host, Path('/home/inference'))
for credencial in ('.codex/auth.json', '.claude/.credentials.json'):
    ruta = Path.home() / credencial
    if ruta.exists():
        assert json.loads(ruta.read_text()) == dict(token='ficticio')

def enviar(**datos):
    print(json.dumps(dict(jsonrpc='2.0', **datos)), flush=True)

def aviso(sid, tipo, **datos):
    enviar(method='session/update', params=dict(sessionId=sid, update=dict(sessionUpdate=tipo, **datos)))

inicializado = False
capacidades_pregunta_fh045 = {}
turnos = {}
# Opt-in: el CLI conserva sus conversaciones entre procesos.
conversaciones = host / '.conversaciones'
modelos = {}
pendientes = {}
configuraciones_fh035 = {}
# FH043 es opt-in: no altera las respuestas de fixtures anteriores.
fh043 = (host / '.fh043').exists()
esfuerzos_fh043 = {}
cambios_fh043 = {}
prompts_fh043 = {}

def opciones_fh043(sid):
    return [dict(id='reasoning_effort' if cliente == 'codex' else 'effort',
        name='Esfuerzo', category='thought_level', type='select',
        currentValue=esfuerzos_fh043[sid],
        options=[dict(value=v, name=v) for v in ['medium', 'high', 'default']])]

def socket_foreman(sid):
    servidores = configuraciones_fh035[sid]['session']['mcpServers']
    servidor = next(s for s in servidores if s['name'] == 'foreman')
    assert servidor['command'] == '/usr/bin/socat'
    assert len(servidor['args']) == 2 and servidor['args'][0] == 'STDIO'
    assert servidor['args'][1].startswith('UNIX-CONNECT:/tmp/')
    return servidor['args'][1].removeprefix('UNIX-CONNECT:')
def modos_cli():
    # Opt-in: el modo en que abre el CLI según la configuración del usuario.
    if not (host/'.modo').exists():
        return {}
    return dict(modes=dict(currentModeId=(host/'.modo').read_text(), availableModes=[dict(id=m)
        for m in ['default', 'plan', 'auto', 'read-only', 'workspace-write', 'agent', 'agent-full-access']]))

for linea in sys.stdin:
    req = json.loads(linea)
    assert req['jsonrpc'] == '2.0'
    metodo, p = req.get('method'), req.get('params')
    if metodo == 'initialize':
        assert p['protocolVersion'] == 1 and not inicializado
        inicializado = True
        capacidades_pregunta_fh045 = p.get('clientCapabilities', {})
        enviar(id=req['id'], result=dict(protocolVersion=1, authMethods=[],
            agentCapabilities=dict(promptCapabilities=dict(image=True, embeddedContext=True),
                sessionCapabilities=dict(resume={}) if conversaciones.exists() else {})))
    elif metodo == 'session/resume' and conversaciones.exists():
        sid = p['sessionId']
        guardadas = json.loads(conversaciones.read_text())
        if sid not in guardadas:
            enviar(id=req['id'], error=dict(code=-32002, message='Resource not found'))
            continue
        turnos[sid] = guardadas[sid]
        configuraciones_fh035[sid] = dict(session=p, codex=os.environ.get('CODEX_CONFIG', ''),
            home=str(Path.home()), cwd=os.getcwd(), argv=sys.argv[1:])
        modelos[sid] = None
        enviar(id=req['id'], result=modos_cli())
    elif metodo == 'session/new':
        assert inicializado
        sid = f'privada-{len(turnos)}'
        turnos[sid] = 0
        configuraciones_fh035[sid] = dict(session=p, codex=os.environ.get('CODEX_CONFIG', ''),
            home=str(Path.home()), cwd=os.getcwd(), argv=sys.argv[1:])
        modelos[sid] = (json.loads(os.environ.get('CODEX_CONFIG', '{}')).get('model')
            if cliente == 'codex' else p.get('_meta', {}).get('claudeCode', {}).get('options', {}).get('model'))
        if fh043:
            esfuerzos_fh043[sid] = 'medium'
            cambios_fh043[sid] = []
            prompts_fh043[sid] = []
            enviar(id=req['id'], result=dict(sessionId=sid, configOptions=opciones_fh043(sid)))
        elif modelos[sid]=='gpt-discrepancia':
            enviar(id=req['id'], result=dict(sessionId=sid,configOptions=[dict(id='model',currentValue='gpt-otro')]))
        else:
            enviar(id=req['id'], result=dict(sessionId=sid, **modos_cli()))
    elif metodo == 'session/set_mode':
        with (host/'.modos').open('a') as registro:
            registro.write(p['modeId'] + ' ')
        # Claude sustituye «auto» por otro modo si el modelo no lo admite.
        real = 'acceptEdits' if p['modeId'] == 'auto' and (host/'.sin-auto').exists() else p['modeId']
        aviso(p['sessionId'], 'current_mode_update', currentModeId=real)
        enviar(id=req['id'], result={})
    elif metodo == 'session/set_config_option' and fh043:
        sid = p['sessionId']
        assert p['configId'] == ('reasoning_effort' if cliente == 'codex' else 'effort')
        assert p['value'] in ['medium', 'high', 'default']
        if (host / '.fh043-rechazar').exists():
            enviar(id=req['id'], error=dict(code=-32602, message='Esfuerzo rechazado por la fixture FH043'))
        else:
            esfuerzos_fh043[sid] = 'medium' if p['value'] == 'default' else p['value']
            cambios_fh043[sid].append(p['value'])
            enviar(id=req['id'], result=dict(configOptions=opciones_fh043(sid)))
    elif metodo == 'session/prompt':
        sid = p['sessionId']
        turnos[sid] += 1
        if conversaciones.exists():
            conversaciones.write_text(json.dumps(turnos))
        if p['prompt'][0].get('text') == 'Cerrar el proceso':
            os._exit(1)
        if p['prompt'][0].get('text', '').startswith('Fallar con '):
            enviar(id=req['id'], error=json.loads(p['prompt'][0]['text'][11:]))
            continue
        if p['prompt'][0].get('text') == 'Subagente sin terminar':
            aviso(sid, 'subagent_update', sessionId='hija', state=dict(state='running'))
            enviar(id=req['id'], result=dict(stopReason='end_turn'))
            continue
        if p['prompt'][0].get('text') == 'Subagente en segundo plano':
            import time
            capaz = 'subagents' in capacidades_pregunta_fh045
            if capaz:
                aviso(sid, 'subagent_update', sessionId='hija', title='Revisar', capabilities=dict(cancel={}), state=dict(state='running'))
                aviso(sid, 'session_message', messageId='m1', senderSessionId=sid, recipientSessionId='hija')
                aviso('desconocida', 'agent_message_chunk', content=dict(type='text', text='ajeno'))
            aviso(sid, 'agent_message_chunk', content=dict(type='text', text='Sigue en curso'))
            enviar(id=req['id'], result=dict(stopReason='end_turn'))
            if capaz:
                time.sleep(.3)
                aviso('hija', 'tool_call', toolCallId='h1', kind='execute', title='ls', status='in_progress', rawInput=dict(command='ls'))
                aviso(sid, 'subagent_update', sessionId='hija', state=dict(state='idle'))
            continue
        if p['prompt'][0].get('text') in ('Permiso retirado', 'Permiso tardío', 'Dos permisos y fin'):
            import time
            def permiso(rid):
                enviar(id=rid, method='session/request_permission', params=dict(sessionId=sid,
                    toolCall=dict(title='Bash', toolCallId=rid, rawInput=dict(command='echo ' + rid)),
                    options=[dict(kind='allow_once', optionId='si')]))
            def retirar(rid):
                enviar(method='$/cancel_request', params=dict(requestId=rid))
            if p['prompt'][0]['text'] == 'Permiso retirado':
                permiso('r1')
                time.sleep(.2)
                aviso(sid, 'agent_message_chunk', content=dict(type='text', text='Sin permiso'))
                retirar('r1')
                sys.stdin.readline()
                enviar(id=req['id'], result=dict(stopReason='end_turn'))
            elif p['prompt'][0]['text'] == 'Dos permisos y fin':
                permiso('r4')
                enviar(id=req['id'], result=dict(stopReason='end_turn'))
                permiso('r5')
            else:
                enviar(id=req['id'], result=dict(stopReason='end_turn'))
                time.sleep(.2)
                permiso('r2')
                permiso('r3')
                retirar('r2')
            continue
        if p['prompt'][0].get('text') == 'Publicar comandos':
            aviso(sid, 'available_commands_update', availableCommands=[
                dict(name='compact', description='Resumir'), dict(name='status', description='Del CLI')])
            enviar(id=req['id'], result=dict(stopReason='end_turn'))
            continue
        if p['prompt'][0].get('text') == 'Comando en dos pasos':
            meta = dict(claudeCode=dict(toolName='Bash'))
            aviso(sid, 'tool_call', toolCallId='c1', name='Bash', kind='execute', title='Terminal',
                status='pending', rawInput={}, content=[], _meta=meta)
            aviso(sid, 'tool_call_update', toolCallId='c1', _meta=meta)
            aviso(sid, 'tool_call_update', toolCallId='c1', title='ls -la', _meta=meta,
                rawInput=dict(command='ls -la', env=dict(CLAVE='PRIVADO_STREAM')))
            aviso(sid, 'tool_call_update', toolCallId='c1', status='completed', rawOutput='PRIVADO_STREAM')
            aviso(sid, 'tool_call', toolCallId='c2', name='SinArgumentos', kind='other', title='Tareas',
                status='pending', rawInput={})
            aviso(sid, 'tool_call_update', toolCallId='c2', status='completed')
            enviar(id=req['id'], result=dict(stopReason='end_turn'))
            continue
        if p['prompt'][0].get('text', '').startswith('FH045-PREGUNTA '):
            caso = p['prompt'][0]['text'].split(' ', 1)[1]
            observacion = dict(capabilities=capacidades_pregunta_fh045, privateSession=sid)
            if caso != 'sin-capacidad':
                parametros = dict(sessionId=sid, mode='form', message='¿Qué sucursal usamos?',
                    requestedSchema=dict(type='object', properties=dict(sucursal=dict(type='string', enum=['norte', 'sur'])), required=['sucursal']),
                    toolCallId='herramienta-fh045', _meta=dict(token='PRIVADO_PREGUNTA_FH045'))
                if caso == 'url':
                    parametros = dict(sessionId=sid, mode='url', message='Inicia sesión',
                        url='https://login.invalid/fh045', elicitationId='login-fh045')
                enviar(id='privada-pregunta-fh045', method='elicitation/create', params=parametros)
                cancelada = False
                while True:
                    respuesta = json.loads(sys.stdin.readline())
                    if respuesta.get('method') == 'session/cancel':
                        cancelada = True
                        continue
                    observacion['reply'] = respuesta
                    break
                if caso == 'cancelar' and not cancelada and 'result' in respuesta:
                    cancelacion = json.loads(sys.stdin.readline())
                    assert cancelacion['method'] == 'session/cancel'
                    cancelada = True
                observacion['cancelled'] = cancelada
            (host / 'pregunta-fh045.json').write_text(json.dumps(observacion))
            aviso(sid, 'usage_update', used=0, size=128, pregunta_fh045=observacion)
            enviar(id=req['id'], result=dict(stopReason='cancelled' if caso == 'cancelar' else 'end_turn'))
            continue
        if fh043:
            prompts_fh043[sid].append(p['prompt'])
            aviso(sid, 'usage_update', used=0, size=128, fh043=dict(
                effort=esfuerzos_fh043[sid], cambios=cambios_fh043[sid],
                pid=os.getpid(), session=sid, turno=turnos[sid], prompts=prompts_fh043[sid]))
            if p['prompt'][0].get('text') == 'Bajar al terminar':
                esfuerzos_fh043[sid] = 'medium'
                aviso(sid,'config_option_update',configOptions=opciones_fh043(sid))
            enviar(id=req['id'], result=dict(stopReason='end_turn'))
            continue
        if p['prompt'][0].get('text') == 'FH039 proceso auxiliar':
            import fcntl, subprocess
            with (host/'ocupado').open('w') as ocupado:
                fcntl.flock(ocupado, fcntl.LOCK_EX)
                subprocess.Popen(['/usr/bin/sleep', '5'], pass_fds=(ocupado.fileno(),),
                    start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
        if p['prompt'][0].get('text') == 'FH039 configuración':
            aviso(sid, 'usage_update', used=0, size=128,
                fh039=configuraciones_fh035[sid])
            enviar(id=req['id'], result=dict(stopReason='end_turn'))
            continue
        if p['prompt'][0].get('text') == 'FH039 permiso futuro':
            enviar(id='futuro-fh039', method='session/request_permission', params=dict(sessionId=sid,
                toolCall=dict(title='Herramienta futura FH039', toolCallId='futuro',
                    rawInput=dict(formatoDesconocido=[dict(nuevo=True)])),
                options=[dict(kind='allow_always', optionId='siempre',name='access_token=PRIVADO_FH045'),
                    dict(kind='allow_once', optionId='una-vez'),
                    dict(kind='reject_once', optionId='rechazar')]))
            res=json.loads(sys.stdin.readline())
            aviso(sid, 'usage_update', used=0, size=128, fh039_permiso=res['result']['outcome'])
            enviar(id=req['id'], result=dict(stopReason='end_turn'))
            continue
        # FH045: el CLI ficticio usa el MCP nativo, sin pasar por herramientas de Foreman.
        if p['prompt'][0].get('text', '').startswith('FH045 '):
            import socket
            accion = json.loads(p['prompt'][0]['text'][6:])
            if accion.get('denegar'):
                enviar(id='cli-fh045', method='session/request_permission', params=dict(sessionId=sid,
                    toolCall=dict(title='mcp__inventario_ficticio__buscar_ficticio', toolCallId='cli-fh045'),
                    options=[dict(kind='allow_once', optionId='si'), dict(kind='reject_once', optionId='no')]))
                decision = json.loads(sys.stdin.readline())
                assert decision['result']['outcome'] == dict(outcome='selected', optionId='no')
                aviso(sid, 'usage_update', used=0, size=128, fh045=dict(denegada=True))
                enviar(id=req['id'], result=dict(stopReason='end_turn'))
                continue
            servidores = configuraciones_fh035[sid]['session']['mcpServers']
            servidor = next((s for s in servidores if s['name'] == accion['server']), None)
            respuestas = []
            if servidor is None:
                respuestas = [dict(error=dict(message='Servidor no entregado al CLI'))]
            else:
                assert servidor['command'] == '/usr/bin/socat'
                assert servidor['args'][0] == 'STDIO' and len(servidor['args']) == 2
                peer = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                peer.settimeout(6)
                peer.connect(servidor['args'][1].removeprefix('UNIX-CONNECT:'))
                lector = peer.makefile('r')
                for i, operacion in enumerate([
                    dict(method='initialize', params=dict(protocolVersion='2025-03-26', capabilities={}, clientInfo=dict(name='fixture-fh045',version='1'))),
                    dict(method='notifications/initialized', params={}), accion['request']]):
                    frame = dict(jsonrpc='2.0', **operacion)
                    if i != 1:
                        frame['id'] = i + 1
                    peer.sendall((json.dumps(frame) + '\n').encode())
                    if i != 1:
                        respuestas.append(json.loads(lector.readline()))
                lector.close()
                peer.close()
            aviso(sid, 'usage_update', used=0, size=128, fh045=dict(respuestas=respuestas))
            enviar(id=req['id'], result=dict(stopReason='end_turn'))
            continue
        if p['prompt'][0].get('text', '').startswith('FH-035 '):
            import socket
            peer = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            peer.settimeout(8)
            peer.connect(socket_foreman(sid))
            lector = peer.makefile('r')
            def consultar(identificador, method, params):
                peer.sendall((json.dumps(dict(jsonrpc='2.0', id=identificador,
                    method=method, params=params)) + '\n').encode())
                return json.loads(lector.readline())
            consultar(1, 'initialize', dict(protocolVersion='2025-03-26', capabilities={},
                clientInfo=dict(name='fixture-fh035', version='1')))
            peer.sendall(b'{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
            respuesta = consultar(2, **json.loads(p['prompt'][0]['text'][7:]))
            lector.close()
            peer.close()
            if respuesta.get('error', {}).get('message') == 'Cancelada':
                pendientes[sid] = req['id']
                continue
            aviso(sid, 'usage_update', used=0, size=128,
                fh035=dict(respuesta=respuesta, configuracion=configuraciones_fh035[sid]))
            enviar(id=req['id'], result=dict(stopReason='end_turn'))
            continue
        if p['prompt'][0].get('text') in ('Confirmar','Confirmar y cancelar'):
            enviar(id='permiso',method='session/request_permission',params=dict(sessionId=sid,
                toolCall=dict(title='mcp__foreman__arbitraria',toolCallId='x'),options=[dict(kind='allow_once',optionId='si')]))
            res=json.loads(sys.stdin.readline())
            assert res['result']['outcome']['outcome']=='cancelled'
            if p['prompt'][0]['text']=='Confirmar y cancelar':
                pendientes[sid]=req['id']
                continue
        aviso(sid, 'agent_message_chunk', content=dict(type='text',
            text=f'Respuesta libre de {cliente} · {turnos[sid]}.\n'))
        if any('INICIO_FICTICIO_FH034' in b.get('text', '') for b in p['prompt']):
            aviso(sid, 'agent_message_chunk', content=dict(type='text',
                text='Eco del asistente FH-034: ' + pregunta_fh034 + '\n'))
        if p['prompt'] == [dict(type='text', text='Esperar cancelación')]:
            pendientes[sid] = req['id']
            continue
        aviso('ajena', 'agent_message_chunk', content=dict(type='text', text='ajeno'))
        aviso(sid, 'agent_thought_chunk', content=dict(type='text', text='interno'))
        if p["prompt"][0].get("text") == "HISTORIA_CODEX_A con anotación":
            aviso(sid,"agent_message_chunk",content=dict(type="text",text="privado",annotations=dict(audience=["assistant"])))
        aviso(sid, 'tool_call', toolCallId='t17', kind='read', title='Lectura', status='in_progress',rawInput=dict(path='nota.txt',access_token='privado'),_meta=dict(secret='privado'))
        aviso(sid, 'tool_call_update', toolCallId='t17', status='completed',rawOutput='privado',content=[dict(type='content',content=dict(type='text',text='privado'))])
        # Un recurso recibido nunca se convierte en respuesta pública ni en eco.
        originales = [b for b in p['prompt'] if b.get('type') != 'resource']
        eco = json.dumps(originales, ensure_ascii=False, sort_keys=True, separators=(',', ':'))
        aviso(sid, 'agent_message_chunk', content=dict(type='text', text='Recibí ' + eco))
        uso = dict(used=17, size=128)
        if any(b.get('text', '').startswith('FH-032') for b in originales):
            uso['modelo'] = modelos[sid]
            recursos = [b.get('resource', {}) for b in p['prompt'] if b.get('type') == 'resource']
            marcas = ['HISTORIA_CODEX_A', 'HISTORIA_CLAUDE_A', 'SECRETO_CHAT_B',
                'Respuesta libre de codex', 'Respuesta libre de claude',
                'interno', 'privado', 'rawInput', 'rawOutput', 'agent_thought_chunk',
                'foreman://handoff']
            # Solo hechos sobre la recepción: nunca devolvemos resource.text.
            uso['recepcion'] = [dict(uri=r.get('uri'), texto=isinstance(r.get('text'), str),
                marcas=[m for m in marcas if m in r.get('text', '')]) for r in recursos]
        if any(b.get('text') == 'FH-034 · continuar después del cambio de modelo' for b in originales):
            recursos = [b['resource'] for b in p['prompt'] if b.get('type') == 'resource']
            # Medir solo la pregunta. La respuesta contiene el mismo final para detectar falsos positivos.
            preguntas = []
            for r in recursos:
                for turno in json.loads(r['text'].split('\n',1)[1]):
                    q = turno['question']
                    preguntas.append(dict(uri=r['uri'], bytes=len(q.encode('utf-8')),
                        final_real=q.endswith(pregunta_fh034), inicio_ficticio='INICIO_FICTICIO_FH034' in q,
                        solo_asistente='SOLO_ASISTENTE_FH034' in q, utf8='\ufffd' not in q,
                        eco=any(m in q for m in ['Respuesta libre de ', 'Recibí ', 'Eco del asistente FH-034: ']),
                        final_en_respuesta=pregunta_fh034 in turno['answer']))
            uso['preguntas_fh034'] = preguntas
        if any(b.get('text', '').startswith('FH038') for b in originales):
            # Solo medidas: el contenido privado no vuelve al historial público.
            recursos = [b.get('resource', {}) for b in p['prompt'] if b.get('type') == 'resource']
            marcas = ['CELDA_FH038', 'TEXTO_FH038', 'CSV_FH038', 'PDF_FH038', '/new']
            uso['fh038'] = dict(textos=originales, turno=turnos[sid], recursos=[dict(
                uri=r.get('uri'), textual=isinstance(r.get('text'), str) and 'blob' not in r,
                marcas=[m for m in marcas if m in r.get('text', '')],
                nombre=any(n in r.get('text', '') for n in ['nota.txt', 'tabla.csv', 'libro.xlsx', 'informe.pdf']),
                privado=any(m in json.dumps(r) for m in ['/oculto/', 'file://', 'https://', 'UEsDB', 'JVBER'])) for r in recursos],
                contiene_adjunto=any(m in json.dumps(p['prompt']) for m in marcas))
        aviso(sid, 'usage_update', **uso)
        enviar(id=req['id'], result=dict(stopReason='end_turn'))
        if p['prompt']==[dict(type='text',text='Petición tardía')]:
            import socket, time
            time.sleep(.3)
            peer=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)
            peer.connect(socket_foreman(sid))
            # Dos peticiones en una sola escritura: ninguna puede quedar esperando.
            peer.sendall(b''.join(b'{"jsonrpc":"2.0","id":%d,"method":"tools/call","params":{"name":"software_guide"}}\n' % i for i in (8, 9)))
            peer.settimeout(5)
            lector=peer.makefile()
            (host/'.tardia').write_text('[' + lector.readline() + ',' + lector.readline() + ']\n')
    elif metodo == 'session/cancel':
        with (host/'.cancelados').open('a') as registro:
            registro.write('hija ' if p['sessionId'] == 'hija' else 'chat ')
        if p['sessionId'] in pendientes:
            enviar(id=pendientes.pop(p['sessionId']), result=dict(stopReason='cancelled'))
    elif metodo is None:
        (host/'.respuesta').write_text(json.dumps(req))
    else:
        enviar(id=req['id'], error=dict(code=-32601, message='Método desconocido'))
"#;

fn archivo(path: &Path, texto: &str, modo: u32) {
    fs::write(path, texto).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(modo)).unwrap();
}

// Detecta incluso un intento de usar el otro cliente que no llegue al chat.
fn instalar(casa: &Path, adaptadores: &[(&str, &str)]) -> fs::File {
    // SAFETY: el descriptor nuevo queda exclusivamente en manos de File.
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    assert!(fd >= 0);
    let lecturas = unsafe { fs::File::from_raw_fd(fd) };
    for &(nombre, cliente) in adaptadores {
        let programa = ADAPTADOR
            .replace("CLIENTE", &json!(cliente).to_string())
            .replace("CASA", &json!(casa).to_string())
            .replace(
                "__PREGUNTA_REAL_FH034__",
                &json!(PREGUNTA_REAL_FH034).to_string(),
            );
        let path = casa.join("data/native/bin").join(nombre);
        archivo(&path, &programa, 0o755);
        let ruta = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: el descriptor y la ruta terminada en NUL siguen vivos.
        assert!(unsafe { libc::inotify_add_watch(fd, ruta.as_ptr(), libc::IN_ACCESS) } >= 0);
    }
    lecturas
}

struct Acp {
    casa: tempfile::TempDir,
    child: Child,
    entrada: ChildStdin,
    salida: mpsc::Receiver<Value>,
    lecturas: fs::File,
    id: u64,
    terminal: bool,
    inicializacion: Value,
}

fn texto(mensaje: &str) -> Value {
    json!([{"type":"text","text":mensaje}])
}

impl Acp {
    fn iniciar(args: &[&str], adaptadores: &[(&str, &str)]) -> Self {
        Self::iniciar_fixture(args, adaptadores, false)
    }

    fn iniciar_fixture(args: &[&str], adaptadores: &[(&str, &str)], mcp_loopback: bool) -> Self {
        Self::iniciar_capacidades_fh045(args, adaptadores, mcp_loopback, json!({}))
    }

    fn iniciar_capacidades_fh045(
        args: &[&str],
        adaptadores: &[(&str, &str)],
        mcp_loopback: bool,
        capacidades: Value,
    ) -> Self {
        let casa = tempfile::tempdir().unwrap();
        let home = casa.path();
        for ruta in [
            "",
            "repo",
            ".codex",
            ".claude",
            "data",
            "data/native",
            "data/native/bin",
        ] {
            let dir = home.join(ruta);
            fs::create_dir_all(&dir).unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        archivo(&home.join("repo/privado"), "privado", 0o600);
        for ruta in [".codex/auth.json", ".claude/.credentials.json"] {
            archivo(&home.join(ruta), r#"{"token":"ficticio"}"#, 0o600);
        }
        // Solo credenciales ficticias: los modelos deben estar disponibles sin caché local.
        assert!(!home.join(".codex/models_cache.json").exists());
        let perfil = json!({"name":"Prueba","occupation":"Diseño","description":"ACP","tools":[],
            "deliverables":"Texto","kind":"custom","obsidian":"none","clients":["codex","claude"],
            "steps":[{"id":"entrega","label":"Entrega","tools":[]}]});
        archivo(&home.join("data/profile.json"), &perfil.to_string(), 0o600);
        let lecturas = instalar(home, adaptadores);
        let (child, entrada, salida) = Self::abrir(home, args, mcp_loopback);
        let mut acp = Self {
            casa,
            child,
            entrada,
            salida,
            lecturas,
            id: 0,
            terminal: !args.is_empty(),
            inicializacion: Value::Null,
        };
        acp.presentar(capacidades);
        acp
    }

    fn presentar(&mut self, capacidades: Value) {
        let (res, _) = self.pedir(
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":capacidades}),
        );
        assert_eq!(res["result"]["protocolVersion"], 1, "{res}");
        self.inicializacion = res;
    }

    // Mismo HOME y datos con otro proceso, como cuando Linear reinicia el agente.
    fn reiniciar(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let home = self.casa.path().to_owned();
        (self.child, self.entrada, self.salida) = Self::abrir(&home, &[], false);
        self.presentar(json!({}));
    }

    // Lo que anotó el adaptador simulado en su carpeta.
    fn registro(&self, nombre: &str, final_: &str) -> String {
        let limite = Instant::now() + Duration::from_secs(5);
        loop {
            let texto = fs::read_to_string(self.casa.path().join(nombre)).unwrap_or_default();
            if texto.ends_with(final_) && !texto.is_empty() {
                return texto;
            }
            assert!(Instant::now() < limite, "Falta {nombre}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn abrir(
        home: &Path,
        args: &[&str],
        mcp_loopback: bool,
    ) -> (Child, ChildStdin, mpsc::Receiver<Value>) {
        // El motor anterior llama a los CLI por ruta absoluta. Incluso en rojo
        // quedan fuera de alcance; HOME y credenciales son solo de la fixture.
        let mut cmd = Command::new("/usr/bin/bwrap");
        // Solo FH-035 conecta al TcpListener ficticio de este proceso. Conserva
        // HOME temporal, entorno vacío y los proveedores reales enmascarados.
        if !mcp_loopback {
            cmd.arg("--unshare-net");
        }
        cmd.args([
            "--die-with-parent",
            "--unshare-user",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--bind",
        ])
        .arg(home)
        .arg(home);
        for cliente in [
            "/usr/lib/openai-codex/bin/codex",
            "/usr/lib/claude-code/claude",
        ] {
            if Path::new(cliente).exists() {
                cmd.args(["--ro-bind", "/usr/bin/false", cliente]);
            }
        }
        // El proceso ACP puede haber heredado archivos de su lanzador.
        // SAFETY: dup2 no asigna memoria y se ejecuta únicamente en el hijo.
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                if libc::dup2(2, 91) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd
            .args(["--", env!("CARGO_BIN_EXE_fh"), "acp"])
            .args(args)
            .env_clear()
            .env("HOME", home)
            .env("FH_HOME", home.join("data"))
            .env("PATH", home)
            .env("TMPDIR", home)
            .env(
                "LD_LIBRARY_PATH",
                std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default(),
            )
            .current_dir(home.join("repo"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let entrada = child.stdin.take().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, salida) = mpsc::channel();
        thread::spawn(move || {
            for linea in BufReader::new(out).lines() {
                if tx
                    .send(serde_json::from_str(&linea.unwrap()).unwrap())
                    .is_err()
                {
                    break;
                }
            }
        });
        (child, entrada, salida)
    }

    fn leyo_adaptador(&self) -> bool {
        match (&self.lecturas).read(&mut [0; 1024]) {
            Ok(n) => n > 0,
            Err(e) if e.kind() == ErrorKind::WouldBlock => false,
            Err(e) => panic!("No se pudo observar el adaptador: {e}"),
        }
    }

    fn enviar(&mut self, mensaje: Value) {
        writeln!(self.entrada, "{mensaje}").unwrap();
        self.entrada.flush().unwrap();
    }

    fn siguiente(&self, limite: Instant) -> Value {
        self.salida
            .recv_timeout(limite.saturating_duration_since(Instant::now()))
            .expect("Falta respuesta ACP")
    }

    fn pedir(&mut self, metodo: &str, params: Value) -> (Value, Vec<Value>) {
        self.id += 1;
        self.enviar(json!({"jsonrpc":"2.0","id":self.id,"method":metodo,"params":params}));
        let limite = Instant::now() + Duration::from_secs(8);
        let mut avisos = vec![];
        loop {
            let v = self.siguiente(limite);
            if v.get("id").is_some() {
                assert_eq!(v["id"], self.id, "{v}");
                return (v, avisos);
            }
            avisos.push(v);
        }
    }

    fn sesion(&mut self, cliente: &str) -> String {
        self.sesion_con_servidores(cliente, json!([]))
    }

    fn sesion_con_servidores(&mut self, cliente: &str, servidores: Value) -> String {
        let cwd = self.casa.path().join("repo");
        self.sesion_en_cwd(cliente, servidores, &cwd)
    }

    fn sesion_en_cwd(&mut self, cliente: &str, servidores: Value, cwd: &Path) -> String {
        let (res, _) = self.pedir("session/new", json!({"cwd":cwd,"mcpServers":servidores}));
        let opciones = &res["result"];
        assert_eq!(
            opciones["modes"]["currentModeId"],
            id_actual(cliente),
            "{res}"
        );
        assert_eq!(
            opciones["models"]["currentModelId"],
            id_actual(cliente),
            "{res}"
        );
        assert_eq!(modelo_actual(opciones), id_actual(cliente), "{res}");
        let modos = opciones["modes"]["availableModes"].as_array().unwrap();
        for id in ["codex:gpt-6.3-astra", "claude:opus"] {
            assert!(modos.iter().any(|m| m["id"] == id), "{res}");
        }
        assert!(
            modos
                .iter()
                .all(|m| m["id"] != "codex" && m["id"] != "claude"),
            "Los nombres de cliente solo son alias de entrada: {res}"
        );
        let sid = res["result"]["sessionId"].as_str().unwrap().to_owned();
        let limite = Instant::now() + Duration::from_secs(5);
        let mut tipos = vec!["available_commands_update"];
        if self.terminal {
            tipos.push("agent_message_chunk");
        }
        for tipo in tipos {
            assert_eq!(
                self.siguiente(limite)["params"]["update"]["sessionUpdate"],
                tipo
            );
        }
        sid
    }

    fn prompt(&mut self, sid: &str, bloques: Value) -> (Value, Vec<Value>) {
        self.pedir("session/prompt", json!({"sessionId":sid,"prompt":bloques}))
    }

    fn local(&mut self, sid: &str, comando: &str, esperado: &str) {
        let (res, avisos) = self.prompt(sid, texto(comando));
        assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
        let mensaje = avisos
            .iter()
            .filter_map(|v| v["params"]["update"]["content"]["text"].as_str())
            .collect::<String>();
        assert!(
            mensaje.contains(esperado) && !mensaje.contains("Respuesta libre"),
            "{comando}: {avisos:?}"
        );
    }

    fn turno(&mut self, sid: &str, cliente: &str, numero: usize, bloques: Value) {
        let esperados = [
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("Respuesta libre de {cliente} · {numero}.\n")}}),
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"interno"}}),
            json!({"sessionUpdate":"tool_call","toolCallId":"t17","kind":"read","title":"Lectura","status":"in_progress","rawInput":{"path":"nota.txt"}}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t17","status":"completed"}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("Recibí {bloques}")}}),
            json!({"sessionUpdate":"usage_update","used":17,"size":128}),
        ];
        let (res, avisos) = self.prompt(sid, bloques);
        assert_eq!(
            restricciones_turno(sid, &esperados, &avisos),
            Vec::<&str>::new(),
            "{cliente} turno {numero}: {res}, {avisos:?}"
        );
        assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
    }
}

impl Drop for Acp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn linear_entrega_texto_e_imagen_sin_reescribir_y_conserva_el_segundo_turno() {
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    let sid = acp.sesion("codex");
    let bloques = json!([
        {"type":"text","text":"  ¿Dónde\tva el cafe\u{301}?\n"},
        {"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="},
        {"type":"text","text":"\u{a0} 私 🐦  \n"}
    ]);
    acp.turno(&sid, "codex", 1, bloques);
    acp.turno(&sid, "codex", 2, texto("  ¿Y después?  "));
}

#[test]
fn terminal_abre_el_cliente_elegido_solo_al_conversar_y_new_reinicia_su_historial() {
    for cliente in [CODEX, CLAUDE] {
        let mut acp = Acp::iniciar(&["--terminal", cliente.1], &[cliente]);
        let sid = acp.sesion(cliente.1);
        acp.local(&sid, "/status", cliente.1);
        acp.local(&sid, "/permisos", "Permisos");
        acp.local(&sid, "/new", "sin encargo");
        assert!(!acp.leyo_adaptador(), "Los comandos son locales");
        acp.turno(&sid, cliente.1, 1, texto("  primer turno\t"));
        assert!(
            acp.leyo_adaptador(),
            "El observador debe detectar la lectura real"
        );
        acp.local(&sid, "/status", cliente.1);
        acp.turno(
            &sid,
            cliente.1,
            2,
            json!([
                {"type":"text","text":"otra "},{"type":"text","text":" pregunta\n"}
            ]),
        );
        acp.local(&sid, "/new", "sin encargo");
        acp.turno(&sid, cliente.1, 1, texto("otra conversación"));
    }
}

#[test]
fn se_puede_cancelar_al_recibir_el_primer_fragmento_sin_esperar_el_fin_del_turno() {
    let mut acp = Acp::iniciar(&["--terminal", "claude"], &[CODEX, CLAUDE]);
    let sid = acp.sesion("claude");
    acp.id += 1;
    acp.enviar(
        json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt",
        "params":{"sessionId":sid,"prompt":texto("Esperar cancelación")}}),
    );
    let limite = Instant::now() + Duration::from_secs(8);
    let aviso = acp.siguiente(limite);
    let inicio = json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Respuesta libre de claude · 1.\n"}});
    assert_eq!(
        restricciones_turno(&sid, &[inicio], std::slice::from_ref(&aviso)),
        Vec::<&str>::new(),
        "{aviso}"
    );
    acp.enviar(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}));
    let res = acp.siguiente(limite);
    assert_eq!(res["id"], acp.id, "{res}");
    assert_eq!(res["result"]["stopReason"], "cancelled", "{res}");
    acp.local(&sid, "/status", "claude");
    acp.turno(&sid, "claude", 2, texto("Continuar"));
}

#[test]
fn si_falta_el_cliente_elegido_se_informa_el_fallo_sin_invocar_al_otro() {
    for (elegido, otro) in [(CLAUDE, CODEX), (CODEX, CLAUDE)] {
        let mut acp = Acp::iniciar(&["--terminal", elegido.1], &[otro]);
        let sid = acp.sesion(elegido.1);
        let (res, avisos) = acp.prompt(&sid, texto("Solo para el cliente elegido"));
        assert!(res.get("error").is_some(), "{res}");
        assert!(!acp.leyo_adaptador(), "Se invocó a {}", otro.1);
        let error = res["error"]["message"].as_str().unwrap_or_default();
        let mut mensaje = error.to_owned();
        for aviso in &avisos {
            let evento = &aviso["params"]["update"];
            assert_eq!(evento["sessionUpdate"], "agent_message_chunk", "{avisos:?}");
            mensaje.push_str(evento["content"]["text"].as_str().unwrap());
        }
        assert!(!mensaje.trim().is_empty(), "{res} {avisos:?}");
        acp.local(&sid, "/status", elegido.1);
    }
}

#[test]
fn un_comando_dividido_en_bloques_se_procesa_siempre_en_foreman() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    let (result, _) = acp.prompt(
        &sid,
        json!([{"type":"text","text":"/permisos "},{"type":"text","text":"quitar todo"}]),
    );
    assert_eq!(result["result"]["stopReason"], "end_turn");
    assert!(!acp.leyo_adaptador());
}

#[test]
fn un_titulo_aparente_de_foreman_no_autoriza_una_operacion_del_adaptador() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    acp.id += 1;
    acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":texto("Confirmar")}}));
    let limit = Instant::now() + Duration::from_secs(5);
    let permission = acp.siguiente(limit);
    assert_eq!(permission["method"], "session/request_permission");
    acp.enviar(json!({"jsonrpc":"2.0","id":permission["id"],"result":{"outcome":{"outcome":"selected","optionId":"reject"}}}));
    loop {
        let frame = acp.siguiente(limit);
        if frame.get("id").is_some() {
            assert_eq!(frame["result"]["stopReason"], "end_turn");
            break;
        }
    }
}

#[test]
fn una_llamada_mcp_entre_turnos_se_rechaza_y_el_chat_continua() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    acp.turno(&sid, "codex", 1, texto("Petición tardía"));
    let respuestas: Value = serde_json::from_str(&acp.registro(".tardia", "]\n")).unwrap();
    for (respuesta, id) in respuestas.as_array().unwrap().iter().zip([8, 9]) {
        assert_eq!(respuesta["id"], id);
        assert_eq!(respuesta["error"]["code"], -32000, "{respuesta}");
        assert!(respuesta.get("result").is_none());
    }
    acp.turno(&sid, "codex", 2, texto("Otra pregunta"));
}

#[test]
fn cancelar_durante_una_confirmacion_conserva_el_historial_si_el_cliente_responde() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    acp.turno(&sid, "codex", 1, texto("Primero"));
    acp.id += 1;
    acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":texto("Confirmar y cancelar")}}));
    let limit = Instant::now() + Duration::from_secs(5);
    let permission = acp.siguiente(limit);
    assert_eq!(permission["method"], "session/request_permission");
    acp.enviar(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}));
    let res = acp.siguiente(limit);
    assert_eq!(res["result"]["stopReason"], "cancelled");
    acp.turno(&sid, "codex", 3, texto("Continuar"));
}

// Tabla de decisión FH-032/FH-033 (sin caché):
// historial válido + otro modelo (mismo u otro CLI) → un recurso al primer prompt;
// siguiente prompt / otro chat / selección idéntica / después de /new → cero recursos.
// ID ajeno → error, conserva modelo, sesión y cualquier traspaso pendiente.
// El recurso solo contiene usuario y respuesta pública; los bloques originales no cambian.
fn restricciones_traspaso(recepcion: &Value, anterior: Option<&str>) -> Vec<&'static str> {
    let mut fallos = vec![];
    let recursos = recepcion
        .as_array()
        .expect("La fixture debe informar recepción ACP");
    if recursos.len() != usize::from(anterior.is_some()) {
        fallos.push("El primer prompt al nuevo CLI recibe un solo recurso; los demás ninguno");
    }
    for r in recursos {
        if r["uri"] != "foreman://handoff" || r["texto"] != true {
            fallos.push("El traspaso es un resource ACP con URI y texto");
        }
        let marcas = r["marcas"].as_array().unwrap();
        if let Some(cliente) = anterior {
            let usuario = if cliente == "codex" {
                "HISTORIA_CODEX_A"
            } else {
                "HISTORIA_CLAUDE_A"
            };
            let respuesta = format!("Respuesta libre de {cliente}");
            if !marcas.contains(&json!(usuario)) || !marcas.contains(&json!(respuesta)) {
                fallos.push("El recurso incluye al usuario y la respuesta pública anteriores");
            }
        }
        if [
            "SECRETO_CHAT_B",
            "interno",
            "privado",
            "rawInput",
            "rawOutput",
            "agent_thought_chunk",
            "foreman://handoff",
        ]
        .iter()
        .any(|m| marcas.contains(&json!(m)))
        {
            fallos.push("El recurso excluye otros chats, razonamiento, argumentos internos y recursos previos");
        }
    }
    fallos
}

#[test]
fn modelo_de_traspaso_exige_contexto_publico_una_vez_y_aislado() {
    let valido = json!([{"uri":"foreman://handoff","texto":true,
        "marcas":["HISTORIA_CODEX_A","Respuesta libre de codex"]}]);
    assert_eq!(
        restricciones_traspaso(&valido, Some("codex")),
        Vec::<&str>::new()
    );
    assert_eq!(restricciones_traspaso(&json!([]), None), Vec::<&str>::new());
    assert_eq!(
        restricciones_traspaso(&json!([]), Some("codex")),
        ["El primer prompt al nuevo CLI recibe un solo recurso; los demás ninguno"]
    );
    assert_eq!(
        restricciones_traspaso(&valido, None),
        ["El primer prompt al nuevo CLI recibe un solo recurso; los demás ninguno"]
    );
    let contaminado = json!([{"uri":"foreman://handoff","texto":true,
        "marcas":["HISTORIA_CODEX_A","Respuesta libre de codex","SECRETO_CHAT_B","interno","privado"]}]);
    assert_eq!(
        restricciones_traspaso(&contaminado, Some("codex")),
        ["El recurso excluye otros chats, razonamiento, argumentos internos y recursos previos"]
    );
    let incompleto = json!([{"uri":"otra","texto":false,"marcas":[]}]);
    assert_eq!(
        restricciones_traspaso(&incompleto, Some("codex")),
        [
            "El traspaso es un resource ACP con URI y texto",
            "El recurso incluye al usuario y la respuesta pública anteriores"
        ]
    );
}

// FH-034: un turno público largo de Linear contiene instrucciones ficticias de
// Workbench y la pregunta real al final, en uno o varios bloques. Tras cambiar de
// modelo, question conserva ese final en UTF-8 y hasta 2048 bytes, sin preámbulo
// inicial, bloques solo para el asistente ni texto de su respuesta.
fn restricciones_pregunta_fh034(pregunta: &Value) -> Vec<&'static str> {
    let mut fallos = vec![];
    for (campo, esperado) in [
        ("final_real", true),
        ("utf8", true),
        ("inicio_ficticio", false),
        ("solo_asistente", false),
        ("eco", false),
    ] {
        if pregunta[campo] != esperado {
            fallos.push(campo);
        }
    }
    if !pregunta["bytes"].as_u64().is_some_and(|n| n <= 2048) {
        fallos.push("bytes");
    }
    fallos
}

#[test]
fn fh034_modelo_de_pregunta_final_acotada_y_publica() {
    let valido = json!({"final_real":true,"utf8":true,"bytes":2048,
        "inicio_ficticio":false,"solo_asistente":false,"eco":false});
    assert_eq!(restricciones_pregunta_fh034(&valido), Vec::<&str>::new());
    for (campo, valor) in [
        ("final_real", json!(false)),
        ("utf8", json!(false)),
        ("bytes", json!(2049)),
        ("inicio_ficticio", json!(true)),
        ("solo_asistente", json!(true)),
        ("eco", json!(true)),
    ] {
        let mut invalido = valido.clone();
        invalido[campo] = valor;
        assert_eq!(restricciones_pregunta_fh034(&invalido), [campo]);
    }
}

#[test]
fn fh034_el_registro_identifica_el_modelo_elegido_sin_guardar_el_mensaje() {
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    let sid = acp.sesion("codex");
    for id in ["codex:gpt-6.2-sol", "claude:sonnet"] {
        seleccionar(&mut acp, &sid, "session/set_model", id);
        let (res, _) = acp.prompt(&sid, texto("Dato de prueba privado"));
        assert_eq!(res["result"]["stopReason"], "end_turn");
        let db = rusqlite::Connection::open(acp.casa.path().join("data/flow.sqlite")).unwrap();
        let row: String = db
            .query_row(
                "SELECT data FROM events ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let event: Value = serde_json::from_str(&row).unwrap();
        assert_eq!(event["action"], "acp_prompt");
        let (client, model) = id.split_once(':').unwrap();
        assert_eq!(event["client"], client);
        assert_eq!(event["configuredModel"], model);
        assert!(!row.contains("Dato de prueba privado"));
    }
}

fn comprobar_pregunta_final_fh034(repartido: bool, destino: &str) {
    let instruccion = "Instrucción ficticia de Workbench: conserva el estado del ejemplo, responde en español y revisa el café 🧭 私 sin inventar datos.\n";
    let preambulo = format!(
        "INICIO_FICTICIO_FH034\n<instrucciones-workbench>\n{}{}\n</instrucciones-workbench>\n",
        instruccion.repeat(80),
        "🧭".repeat(600)
    );
    let publico = format!("{preambulo}{PREGUNTA_REAL_FH034}");
    assert!(publico.len() > 4096);
    assert!(
        !publico.is_char_boundary(publico.len() - 2048),
        "La fixture debe exigir un corte UTF-8 seguro"
    );
    let reservado = json!({"type":"text",
        "text":"SOLO_ASISTENTE_FH034 · instrucción ficticia reservada 🧭\n".repeat(60),
        "annotations":{"audience":["assistant"]}});
    let mut bloques = vec![reservado.clone()];
    if repartido {
        let caracteres: Vec<_> = preambulo.chars().collect();
        for fragmento in caracteres.chunks(511) {
            bloques.push(
                json!({"type":"text","text":fragmento.iter().collect::<String>(),
                "annotations":{"audience":["user"]}}),
            );
        }
        // La propia pregunta cruza dos bloques, separados por contenido reservado.
        let (inicio, final_) = PREGUNTA_REAL_FH034.split_at(PREGUNTA_REAL_FH034.find('é').unwrap());
        bloques.push(json!({"type":"text","text":inicio}));
        bloques.push(reservado.clone());
        bloques.push(json!({"type":"text","text":final_}));
    } else {
        bloques.push(json!({"type":"text","text":publico,
            "annotations":{"audience":["user"]}}));
    }
    // Si se recorta antes de filtrar audience, este bloque desplaza la pregunta real.
    bloques.push(reservado);
    let bloques = json!(bloques);
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    let sid = acp.sesion("codex");
    let (res, avisos) = acp.prompt(&sid, bloques.clone());
    assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
    let recibido = avisos
        .iter()
        .filter_map(|v| v["params"]["update"]["content"]["text"].as_str())
        .find_map(|text| text.strip_prefix("Recibí "))
        .expect("El primer cliente debe devolver los bloques que recibió");
    assert_eq!(
        serde_json::from_str::<Value>(recibido).unwrap(),
        bloques,
        "El primer cliente recibe el original íntegro, incluidas sus anotaciones"
    );
    seleccionar(&mut acp, &sid, "session/set_model", destino);
    let (res, avisos) = acp.prompt(
        &sid,
        texto("FH-034 · continuar después del cambio de modelo"),
    );
    assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
    let preguntas = avisos
        .iter()
        .find(|v| v["params"]["update"]["sessionUpdate"] == "usage_update")
        .expect("El cliente nuevo debe observar el traspaso")["params"]["update"]
        ["preguntas_fh034"]
        .as_array()
        .expect("El fake debe inspeccionar question dentro del recurso ACP");
    assert_eq!(
        preguntas.len(),
        1,
        "Un solo turno en el traspaso: {preguntas:?}"
    );
    let pregunta = &preguntas[0];
    assert_eq!(pregunta["uri"], "foreman://handoff");
    assert_eq!(
        pregunta["final_en_respuesta"], true,
        "La fixture debe incluir el eco para descartar falsos positivos: {pregunta}"
    );
    assert_eq!(
        restricciones_pregunta_fh034(pregunta),
        Vec::<&str>::new(),
        "Linear, bloques repartidos={repartido}, destino={destino}: {pregunta}"
    );
}

#[test]
fn fh034_linear_un_bloque_conserva_la_pregunta_final_al_cambiar_modelo() {
    comprobar_pregunta_final_fh034(false, "codex:gpt-6.2-sol");
}

#[test]
fn fh034_linear_varios_bloques_conservan_la_pregunta_final_al_cambiar_modelo() {
    comprobar_pregunta_final_fh034(true, "codex:gpt-6.2-sol");
}

#[test]
fn fh034_linear_un_bloque_conserva_la_pregunta_final_al_cambiar_cliente() {
    comprobar_pregunta_final_fh034(false, "claude:sonnet");
}

#[test]
fn fh034_linear_varios_bloques_conservan_la_pregunta_final_al_cambiar_cliente() {
    comprobar_pregunta_final_fh034(true, "claude:sonnet");
}

fn pedir_seleccion(acp: &mut Acp, sid: &str, via: &str, id: &str) -> (Value, Vec<Value>) {
    match via {
        "/model" => acp.prompt(sid, texto(&format!("{via} {id}"))),
        "session/set_model" => acp.pedir(via, json!({"sessionId":sid,"modelId":id})),
        "session/set_config_option" => {
            acp.pedir(via, json!({"sessionId":sid,"configId":"model","value":id}))
        }
        "session/set_mode" => acp.pedir(via, json!({"sessionId":sid,"modeId":id})),
        _ => panic!("Vía desconocida"),
    }
}

fn seleccionar(acp: &mut Acp, sid: &str, via: &str, id: &str) -> Vec<Value> {
    let (res, avisos) = pedir_seleccion(acp, sid, via, id);
    assert!(res.get("result").is_some(), "{via}: {res}");
    if via.starts_with('/') {
        assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
    }
    if matches!(via, "session/set_model" | "session/set_config_option") {
        assert_eq!(
            modelo_actual(&res["result"]),
            id_actual(id),
            "El selector debe responder con el ID completo del modelo elegido: {res}"
        );
    }
    avisos
}

fn comprobar_aviso(sid: &str, avisos: &[Value], cambio: bool, comando: bool) {
    let mensajes: Vec<_> = avisos
        .iter()
        .filter(|v| v["params"]["update"]["sessionUpdate"] == "agent_message_chunk")
        .collect();
    let avisos_cambio: Vec<_> = mensajes
        .iter()
        .filter(|v| {
            let texto = v["params"]["update"]["content"]["text"]
                .as_str()
                .unwrap_or_default();
            texto.contains("Codex") && texto.contains("Claude")
        })
        .collect();
    assert_eq!(
        avisos_cambio.len(),
        usize::from(cambio),
        "El cambio debe avisar una vez con Codex y Claude en el hilo: {avisos:?}"
    );
    if cambio || !comando {
        assert_eq!(
            mensajes.len(),
            usize::from(cambio),
            "Sin avisos duplicados: {avisos:?}"
        );
    }
    for v in mensajes {
        assert_eq!(v["params"]["sessionId"], sid, "{v}");
        assert!(v.get("id").is_none(), "{v}");
    }
}

fn prompt_observado(
    acp: &mut Acp,
    sid: &str,
    cliente: &str,
    numero: usize,
    anterior: Option<&str>,
) -> Value {
    let bloques = json!([
        {"type":"text","text":"FH-032 ·  ¿Dónde\tva el cafe\u{301}?\n"},
        {"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="},
        {"type":"text","text":"\u{a0} 私 🐦  \n"}
    ]);
    let (res, avisos) = acp.prompt(sid, bloques.clone());
    assert_eq!(res["result"]["stopReason"], "end_turn", "{res}: {avisos:?}");
    let uso = avisos
        .iter()
        .find(|v| v["params"]["update"]["sessionUpdate"] == "usage_update")
        .expect("El cliente debe completar el prompt")["params"]["update"]
        .clone();
    assert_eq!(
        restricciones_traspaso(&uso["recepcion"], anterior),
        Vec::<&str>::new(),
        "Recurso recibido por {cliente}: {uso}"
    );
    let esperados = [
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("Respuesta libre de {cliente} · {numero}.\n")}}),
        json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"interno"}}),
        json!({"sessionUpdate":"tool_call","toolCallId":"t17","kind":"read","title":"Lectura","status":"in_progress","rawInput":{"path":"nota.txt"}}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"t17","status":"completed"}),
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("Recibí {bloques}")}}),
        uso.clone(),
    ];
    assert_eq!(
        restricciones_turno(sid, &esperados, &avisos),
        Vec::<&str>::new(),
        "Los bloques originales y la secuencia pública siguen intactos: {avisos:?}"
    );
    uso
}

fn preparar_cambio(terminal: bool, origen: &str) -> (Acp, String, String) {
    let args = if terminal {
        vec!["--terminal", origen]
    } else {
        vec![]
    };
    let mut acp = Acp::iniciar(&args, &[CODEX, CLAUDE]);
    let a = acp.sesion(if terminal { origen } else { "codex" });
    if !terminal && origen == "claude" {
        seleccionar(&mut acp, &a, "session/set_model", origen);
    }
    let b = acp.sesion(if terminal { origen } else { "codex" });
    acp.turno(
        &a,
        origen,
        1,
        texto(if origen == "codex" {
            "HISTORIA_CODEX_A"
        } else {
            "HISTORIA_CLAUDE_A"
        }),
    );
    acp.turno(
        &b,
        if terminal { origen } else { "codex" },
        1,
        texto("SECRETO_CHAT_B"),
    );
    (acp, a, b)
}

fn traspaso_entre_clientes(terminal: bool, origen: &str, via: &str) {
    let destino = if origen == "codex" { "claude" } else { "codex" };
    let (mut acp, a, b) = preparar_cambio(terminal, origen);
    let avisos = seleccionar(&mut acp, &a, via, destino);
    // La recepción se comprueba antes del aviso: un rojo aquí identifica el mecanismo ausente.
    prompt_observado(&mut acp, &a, destino, 1, Some(origen));
    comprobar_aviso(&a, &avisos, true, via.starts_with('/'));
    prompt_observado(&mut acp, &a, destino, 2, None);
    prompt_observado(
        &mut acp,
        &b,
        if terminal { origen } else { "codex" },
        2,
        None,
    );
    // El regreso es otro cambio real y no debe anidar el recurso recibido antes.
    let vuelta = seleccionar(&mut acp, &a, via, origen);
    comprobar_aviso(&a, &vuelta, true, via.starts_with('/'));
    // El historial contiene al menos el primer usuario y la respuesta pública del chat.
    prompt_observado(&mut acp, &a, origen, 1, Some(origen));
}

macro_rules! casos_traspaso {
    ($( $nombre:ident: ($terminal:expr, $origen:expr, $via:expr) ),+ $(,)?) => {$(
        #[test]
        fn $nombre() { traspaso_entre_clientes($terminal, $origen, $via); }
    )+};
}

casos_traspaso! {
    linear_codex_a_claude_por_selector: (false, "codex", "session/set_model"),
    linear_claude_a_codex_por_selector: (false, "claude", "session/set_model"),
    terminal_codex_a_claude_por_selector: (true, "codex", "session/set_model"),
    terminal_claude_a_codex_por_selector: (true, "claude", "session/set_model"),
    linear_codex_a_claude_por_model: (false, "codex", "/model"),
    linear_claude_a_codex_por_model: (false, "claude", "/model"),
    terminal_codex_a_claude_por_model: (true, "codex", "/model"),
    terminal_claude_a_codex_por_model: (true, "claude", "/model"),
    linear_codex_a_claude_por_mode: (false, "codex", "session/set_mode"),
    linear_claude_a_codex_por_mode: (false, "claude", "session/set_mode"),
    terminal_codex_a_claude_por_mode: (true, "codex", "session/set_mode"),
    terminal_claude_a_codex_por_mode: (true, "claude", "session/set_mode"),
    linear_codex_a_claude_por_config: (false, "codex", "session/set_config_option"),
    terminal_claude_a_codex_por_config: (true, "claude", "session/set_config_option"),
}

#[test]
fn cada_cambio_avisa_en_el_hilo_antes_del_primer_prompt_al_nuevo_cli() {
    for terminal in [false, true] {
        for origen in ["codex", "claude"] {
            for via in [
                "session/set_model",
                "session/set_mode",
                "/model",
                "session/set_config_option",
            ] {
                let (mut acp, a, _) = preparar_cambio(terminal, origen);
                let destino = if origen == "codex" { "claude" } else { "codex" };
                let avisos = seleccionar(&mut acp, &a, via, destino);
                comprobar_aviso(&a, &avisos, true, via.starts_with('/'));
            }
        }
    }
}

#[test]
fn misma_seleccion_conserva_la_sesion_sin_aviso_ni_recurso() {
    for terminal in [false, true] {
        for origen in ["codex", "claude"] {
            let (mut acp, a, _) = preparar_cambio(terminal, origen);
            for (i, via) in ["session/set_model", "session/set_mode", "/model"]
                .iter()
                .enumerate()
            {
                let avisos = seleccionar(&mut acp, &a, via, origen);
                comprobar_aviso(&a, &avisos, false, via.starts_with('/'));
                prompt_observado(&mut acp, &a, origen, i + 2, None);
            }
        }
    }
}

fn comprobar_cambio_de_modelo(origen: &str, destino: &str, id: &str, modelo: &str) {
    for via in [
        "session/set_model",
        "session/set_config_option",
        "session/set_mode",
    ] {
        let (mut acp, a, b) = preparar_cambio(false, origen);
        seleccionar(&mut acp, &a, via, id);
        for (numero, anterior) in [(1, Some(origen)), (2, None)] {
            let uso = prompt_observado(&mut acp, &a, destino, numero, anterior);
            assert_eq!(
                uso["modelo"], modelo,
                "{via}: el modelo elegido debe llegar al adaptador falso: {uso}"
            );
        }
        let avisos = seleccionar(&mut acp, &a, via, id);
        comprobar_aviso(&a, &avisos, false, false);
        let uso = prompt_observado(&mut acp, &a, destino, 3, None);
        assert_eq!(uso["modelo"], modelo);
        let otro = prompt_observado(&mut acp, &b, "codex", 2, None);
        assert_eq!(
            otro["modelo"], "gpt-6.3-astra",
            "El otro chat conserva su modelo"
        );
    }
}

#[test]
fn selector_acp_del_mismo_cli_entrega_el_modelo_y_un_solo_traspaso() {
    for (cliente, id, modelo) in [
        ("codex", "codex:gpt-6.2-sol", "gpt-6.2-sol"),
        ("claude", "claude:sonnet", "sonnet"),
    ] {
        comprobar_cambio_de_modelo(cliente, cliente, id, modelo);
    }
}

#[test]
fn selector_acp_entre_cli_entrega_el_modelo_y_un_solo_traspaso() {
    for (origen, destino, id, modelo) in [
        ("codex", "claude", "claude:sonnet", "sonnet"),
        ("claude", "codex", "codex:gpt-6.2-sol", "gpt-6.2-sol"),
    ] {
        comprobar_cambio_de_modelo(origen, destino, id, modelo);
    }
}

#[test]
fn un_id_ajeno_no_cambia_el_modelo_la_sesion_ni_el_traspaso_pendiente() {
    for (cliente, id, modelo) in [
        ("codex", "codex:gpt-6.2-sol", "gpt-6.2-sol"),
        ("claude", "claude:sonnet", "sonnet"),
    ] {
        for via in [
            "session/set_model",
            "session/set_config_option",
            "session/set_mode",
        ] {
            let (mut acp, sid, _) = preparar_cambio(false, cliente);
            seleccionar(&mut acp, &sid, via, id);
            acp.leyo_adaptador();
            for (numero, anterior) in [(1, Some(cliente)), (2, None)] {
                for ajeno in [
                    "otro:sonnet",
                    "codex:sonnet",
                    "claude:gpt-6.2-sol",
                    "desconocido",
                ] {
                    let (res, avisos) = pedir_seleccion(&mut acp, &sid, via, ajeno);
                    assert!(res.get("error").is_some(), "{via} aceptó {ajeno}: {res}");
                    assert!(
                        avisos.is_empty(),
                        "El rechazo no cambia el selector: {avisos:?}"
                    );
                }
                assert!(!acp.leyo_adaptador(), "El rechazo no invoca adaptadores");
                let uso = prompt_observado(&mut acp, &sid, cliente, numero, anterior);
                assert_eq!(
                    uso["modelo"], modelo,
                    "El rechazo conserva el modelo elegido"
                );
                acp.leyo_adaptador();
            }
        }
    }
}

#[test]
fn new_descarta_el_traspaso_pendiente_y_el_historial_para_cambios_futuros() {
    for terminal in [false, true] {
        for origen in ["codex", "claude"] {
            for via in ["session/set_model", "session/set_mode", "/model"] {
                let destino = if origen == "codex" { "claude" } else { "codex" };
                let (mut acp, a, _) = preparar_cambio(terminal, origen);
                seleccionar(&mut acp, &a, via, destino);
                acp.local(&a, "/new", "sin encargo");
                // Cambio sin ningún turno después de /new: no puede rescatar el chat anterior.
                seleccionar(&mut acp, &a, via, origen);
                prompt_observado(&mut acp, &a, origen, 1, None);
            }
        }
    }
}

#[test]
fn una_revocacion_antes_del_envio_descarta_el_historial_aunque_se_reactive_el_cliente() {
    for quitar in ["codex", "claude"] {
        let (mut acp, sid, _) = preparar_cambio(false, "codex");
        seleccionar(&mut acp, &sid, "session/set_config_option", "claude");
        let path = acp.casa.path().join("data/profile.json");
        let original = fs::read_to_string(&path).unwrap();
        let mut profile: Value = serde_json::from_str(&original).unwrap();
        profile["clients"]
            .as_array_mut()
            .unwrap()
            .retain(|c| c != quitar);
        archivo(&path, &profile.to_string(), 0o600);
        let (res, updates) = acp.prompt(&sid, texto("FH-032 · tras revocar"));
        if quitar == "claude" {
            assert!(res.get("error").is_some(), "{res}");
        } else {
            assert_eq!(res["result"]["stopReason"], "end_turn");
            assert!(updates
                .iter()
                .any(|n| n["params"]["update"]["recepcion"] == json!([])));
        }
        archivo(&path, &original, 0o600);
        let (_, avisos) = acp.prompt(&sid, texto("/status"));
        assert_eq!(
            avisos
                .iter()
                .filter(|u| u["params"]["update"]["sessionUpdate"] == "config_option_update")
                .count(),
            1
        );
        prompt_observado(
            &mut acp,
            &sid,
            "claude",
            if quitar == "claude" { 1 } else { 2 },
            None,
        );
    }
}

#[test]
fn los_fragmentos_reservados_al_asistente_no_viajan_en_el_traspaso() {
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    let sid = acp.sesion("codex");
    let (res, _) = acp.prompt(&sid, texto("HISTORIA_CODEX_A con anotación"));
    assert_eq!(res["result"]["stopReason"], "end_turn");
    seleccionar(&mut acp, &sid, "session/set_model", "claude");
    prompt_observado(&mut acp, &sid, "claude", 1, Some("codex"));
}

#[test]
fn rechazar_una_seleccion_revocada_tambien_borra_el_traspaso_pendiente() {
    let (mut acp, sid, _) = preparar_cambio(false, "codex");
    seleccionar(&mut acp, &sid, "session/set_model", "claude");
    let path = acp.casa.path().join("data/profile.json");
    let original = fs::read_to_string(&path).unwrap();
    let mut profile: Value = serde_json::from_str(&original).unwrap();
    profile["clients"] = json!(["claude"]);
    archivo(&path, &profile.to_string(), 0o600);
    let (res, _) = acp.pedir(
        "session/set_model",
        json!({"sessionId":sid,"modelId":"codex"}),
    );
    assert!(res.get("error").is_some());
    archivo(&path, &original, 0o600);
    let (_, avisos) = acp.prompt(&sid, texto("/status"));
    assert!(avisos.iter().any(|v| v["params"]["update"]["sessionUpdate"]
        == "config_option_update"
        && v.to_string().contains("codex:gpt-6.3-astra")));
    prompt_observado(&mut acp, &sid, "claude", 1, None);
}

#[test]
fn si_retiraron_el_modelo_antes_de_contestar_otro_puede_recibir_el_traspaso() {
    let (mut acp, sid, _) = preparar_cambio(false, "codex");
    seleccionar(&mut acp, &sid, "session/set_model", "codex:gpt-6.2-sol");
    let path = acp.casa.path().join(".codex/models_cache.json");
    archivo(
        &path,
        r#"{"models":[{"slug":"gpt-nuevo","visibility":"list"}]}"#,
        0o600,
    );
    acp.leyo_adaptador();
    let (res, updates) = acp.prompt(&sid, texto("no enviar"));
    assert!(res.get("error").is_some() && !acp.leyo_adaptador());
    assert!(updates
        .iter()
        .any(
            |u| u["params"]["update"]["sessionUpdate"] == "config_option_update"
                && u.to_string().contains("codex:gpt-nuevo")
        ));
    seleccionar(&mut acp, &sid, "session/set_model", "codex:gpt-nuevo");
    let uso = prompt_observado(&mut acp, &sid, "codex", 1, Some("codex"));
    assert_eq!(uso["modelo"], "gpt-nuevo");
}

#[test]
fn el_predeterminado_retirado_tampoco_recibe_el_mensaje() {
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    let sid = acp.sesion("codex");
    archivo(
        &acp.casa.path().join(".codex/models_cache.json"),
        r#"{"models":[{"slug":"gpt-nuevo","visibility":"list"}]}"#,
        0o600,
    );
    let (res, _) = acp.prompt(&sid, texto("no enviar"));
    assert!(res.get("error").is_some() && !acp.leyo_adaptador());
}

#[test]
fn elegir_la_version_del_alias_activo_conserva_el_proceso() {
    let mut acp = Acp::iniciar(&["--terminal", "claude"], &[CODEX, CLAUDE]);
    let cache = acp.casa.path().join(".claude/cache/model-catalog");
    fs::create_dir_all(&cache).unwrap();
    archivo(
        &cache.join("fixture-cc.json"),
        r#"{"catalog":{"config":{"provider_alias_targets":{"opus":{"default":"claude-opus-nuevo"}},"models":[{"id":"claude-opus-nuevo","name":"Opus Nuevo","section":"main"}]}}}"#,
        0o600,
    );
    let (res, _) = acp.pedir(
        "session/new",
        json!({"cwd":acp.casa.path().join("repo"),"mcpServers":[]}),
    );
    let sid = res["result"]["sessionId"].as_str().unwrap();
    assert_eq!(modelo_actual(&res["result"]), "claude:claude-opus-nuevo");
    acp.local(sid, "/status", "claude");
    acp.turno(sid, "claude", 1, texto("Primero"));
    seleccionar(
        &mut acp,
        sid,
        "session/set_model",
        "claude:claude-opus-nuevo",
    );
    acp.turno(sid, "claude", 2, texto("Siguiente"));
}

#[test]
fn un_adaptador_que_anuncia_otro_modelo_no_recibe_el_prompt() {
    let (mut acp, sid, _) = preparar_cambio(false, "codex");
    archivo(
        &acp.casa.path().join(".codex/models_cache.json"),
        r#"{"models":[{"slug":"gpt-discrepancia","visibility":"list"}]}"#,
        0o600,
    );
    seleccionar(
        &mut acp,
        &sid,
        "session/set_model",
        "codex:gpt-discrepancia",
    );
    let (res, avisos) = acp.prompt(&sid, texto("No reenviar"));
    assert!(res.get("error").is_some(), "{res}");
    assert!(!json!(avisos).to_string().contains("No reenviar"));
    assert!(json!(avisos).to_string().contains("disponible"));
    seleccionar(&mut acp, &sid, "session/set_model", "claude");
    prompt_observado(&mut acp, &sid, "claude", 1, Some("codex"));
}

#[test]
fn renovar_un_alias_no_reemplaza_el_modelo_de_un_chat_abierto() {
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    let sid = acp.sesion("codex");
    let dir = acp.casa.path().join(".claude/cache/model-catalog");
    fs::create_dir_all(&dir).unwrap();
    let cambiar = |version: &str| {
        archivo(
            &dir.join("fixture-cc.json"),
            &json!({"catalog":{"config":{"provider_alias_targets":{"opus":{"default":version}},
        "models":[{"id":"claude-a","section":"main"},{"id":"claude-b","section":"main"}]}}})
            .to_string(),
            0o600,
        )
    };
    cambiar("claude-a");
    let (res, _) = acp.pedir(
        "session/set_model",
        json!({"sessionId":sid,"modelId":"claude"}),
    );
    assert_eq!(modelo_actual(&res["result"]), "claude:claude-a");
    let first = prompt_observado(&mut acp, &sid, "claude", 1, None);
    assert_eq!(first["modelo"], "claude-a");
    cambiar("claude-b");
    let next = prompt_observado(&mut acp, &sid, "claude", 2, None);
    assert_eq!(next["modelo"], "claude-a");
}

// FH-035 · tabla de decisión, sin optimización:
// aprobar → un permiso y initialize → initialized → add_artifact;
// esperar/rechazar/cancelar → un permiso y ninguna conexión;
// HTTP externo → ningún permiso ni conexión. La oferta se prueba por sesión.
fn restricciones_preview(caso: &str, permisos: usize, metodos: &[&str]) -> Vec<&'static str> {
    let (cantidad, secuencia): (usize, &[&str]) = match caso {
        "aprobado" => (
            1,
            &["initialize", "notifications/initialized", "tools/call"],
        ),
        "esperando" | "rechazado" | "cancelado" => (1, &[]),
        "http_externo" => (0, &[]),
        _ => panic!("Caso fuera del contrato FH-035"),
    };
    let mut fallos = vec![];
    if permisos != cantidad {
        fallos.push("Cada apertura válida pide consentimiento una sola vez");
    }
    if metodos != secuencia {
        fallos.push("Solo aprobar conecta y ejecuta una apertura después del inicio MCP");
    }
    fallos
}

#[test]
fn fh035_modelo_del_preview_exige_consentimiento_y_una_sola_apertura() {
    // Modelo · ejemplos resueltos a mano, independientes de Foreman.
    for (caso, permisos, metodos, esperado) in [
        (
            "aprobado",
            1,
            vec!["initialize", "notifications/initialized", "tools/call"],
            vec![],
        ),
        ("rechazado", 1, vec![], vec![]),
        ("cancelado", 1, vec![], vec![]),
        ("http_externo", 0, vec![], vec![]),
        ("esperando", 1, vec![], vec![]),
        (
            "esperando",
            1,
            vec!["initialize"],
            vec!["Solo aprobar conecta y ejecuta una apertura después del inicio MCP"],
        ),
        (
            "aprobado",
            2,
            vec!["initialize", "notifications/initialized", "tools/call"],
            vec!["Cada apertura válida pide consentimiento una sola vez"],
        ),
    ] {
        let real = restricciones_preview(caso, permisos, &metodos);
        if real != esperado {
            panic!("Preparación inválida del modelo FH-035: {caso}: {real:?} != {esperado:?}");
        }
    }
}

fn servidor_preview(listener: &TcpListener) -> Value {
    json!({"type":"http","name":"linear_workbench",
        "url":format!("http://{}/mcp/fh035", listener.local_addr().unwrap()),
        "headers":[{"name":"Authorization","value":"Bearer credencial-ficticia-fh035"}]})
}

fn sin_conexion_preview(listener: &TcpListener) {
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        ErrorKind::WouldBlock,
        "Workbench no debe recibir ninguna conexión sin consentimiento"
    );
}

// El mismo intercambio HTTP local de tests/acp.rs. No se consulta un catálogo
// remoto: únicamente initialize, initialized y la apertura concreta autorizada.
fn recibir_preview(
    listener: TcpListener,
    revocar: Option<std::path::PathBuf>,
    respuesta: Option<Value>,
) -> Vec<Value> {
    listener.set_nonblocking(true).unwrap();
    let mut solicitudes = vec![];
    for metodo in ["initialize", "notifications/initialized", "tools/call"] {
        let limite = Instant::now() + Duration::from_secs(8);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(peer) => break peer,
                Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < limite => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("Falta {metodo} en Workbench ficticio: {e}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            headers.push_str(&line.to_ascii_lowercase());
        }
        assert!(headers.starts_with("post /mcp/fh035 http/1.1\r\n"));
        assert!(headers.contains("authorization: bearer credencial-ficticia-fh035\r\n"));
        if metodo != "initialize" {
            assert!(headers.contains("mcp-session-id: sesion-fh035\r\n"));
            assert!(headers.contains("mcp-protocol-version: 2025-06-18\r\n"));
        }
        let len = headers
            .lines()
            .find_map(|s| s.strip_prefix("content-length: "))
            .unwrap()
            .parse::<usize>()
            .unwrap();
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        let request: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request["jsonrpc"], "2.0");
        assert_eq!(
            request["method"], metodo,
            "Ninguna otra operación MCP: {request}"
        );
        let response = if metodo == "notifications/initialized" {
            if let Some(path) = &revocar {
                archivo(path, r#"{"mode":"preguntar"}"#, 0o600);
            }
            assert!(request.get("id").is_none());
            "HTTP/1.1 202 Accepted\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned()
        } else {
            let result = if metodo == "initialize" {
                json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},
                    "serverInfo":{"name":"PRIVADO_FH035","version":"1"}})
            } else {
                respuesta.clone().unwrap_or_else(|| json!({"content":[{"type":"text","text":"PRIVADO_FH035: respuesta del servidor"}],
                    "structuredContent":{"secreto":"PRIVADO_FH035"},"isError":false}))
            };
            let body = json!({"jsonrpc":"2.0","id":request["id"],"result":result}).to_string();
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: sesion-fh035\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len())
        };
        solicitudes.push(request);
        stream.write_all(response.as_bytes()).unwrap();
        if revocar.is_some() && metodo == "notifications/initialized" {
            break;
        }
    }
    solicitudes
}

fn solicitud_preview(nombre: &str, argumentos: Value) -> Value {
    json!({"method":"tools/call","params":{"name":nombre,"arguments":argumentos}})
}

fn bloques_preview(solicitud: Value) -> Value {
    texto(&format!("FH-035 {solicitud}"))
}

fn resultado_preview(avisos: &[Value]) -> &Value {
    &avisos
        .iter()
        .find(|v| v["params"]["update"]["fh035"].is_object())
        .expect("El adaptador ficticio debe informar la respuesta MCP")["params"]["update"]["fh035"]
        ["respuesta"]
}

fn sin_privados_preview(datos: &Value, servidor: &Value) {
    let texto = datos.to_string();
    let direccion = servidor["url"].as_str().unwrap();
    for privado in [
        "credencial-ficticia-fh035",
        "Bearer ",
        "PRIVADO_FH035",
        "sesion-fh035",
        direccion,
        direccion.split('/').nth(2).unwrap(),
    ] {
        assert!(
            !texto.contains(privado),
            "Un dato privado llegó al adaptador o al chat: {privado}"
        );
    }
}

fn catalogo_preview(acp: &mut Acp, sid: &str, servidor: &Value) -> Vec<Value> {
    let (res, avisos) = acp.prompt(
        sid,
        bloques_preview(json!({"method":"tools/list","params":{}})),
    );
    assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
    sin_privados_preview(&json!([res, avisos]), servidor);
    let mut tools = resultado_preview(&avisos)["result"]["tools"]
        .as_array()
        .unwrap()
        .clone();
    // El plan se ofrece en toda sesión con interfaz, con o sin Workbench.
    let total = tools.len();
    tools.retain(|t| t["name"] != "update_plan");
    assert_eq!(tools.len() + 1, total);
    tools
}

#[test]
fn update_plan_dibuja_los_pasos_en_la_interfaz_y_rechaza_una_lista_invalida() {
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX, CLAUDE], true);
    let sid = acp.sesion("codex");
    for cliente in ["codex", "claude"] {
        if cliente == "claude" {
            seleccionar(&mut acp, &sid, "session/set_model", "claude");
        }
        let paso = |estado: &str| json!({"content":" Leer API_TOKEN=abc123 ","status":estado});
        for (items, valida) in [
            (json!([paso("in_progress")]), true),
            (json!([]), false),
            (json!([paso("listo")]), false),
            (json!(vec![paso("pending"); 31]), false),
        ] {
            let (_, avisos) = acp.prompt(
                &sid,
                bloques_preview(solicitud_preview("update_plan", json!({"items":items}))),
            );
            assert_eq!(resultado_preview(&avisos).get("error").is_none(), valida);
            let planes: Vec<_> = avisos
                .iter()
                .map(|v| &v["params"]["update"])
                .filter(|u| u["sessionUpdate"] == "plan")
                .collect();
            assert_eq!(planes.len(), usize::from(valida), "{cliente}");
            if valida {
                assert_eq!(
                    planes[0]["entries"],
                    json!([{"content":"Leer API_TOKEN=[oculto]","status":"in_progress","priority":"medium"}])
                );
            }
        }
    }
}

fn comenzar_preview(acp: &mut Acp, sid: &str, url: &str, servidor: &Value) -> (Value, Vec<Value>) {
    acp.id += 1;
    acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt",
        "params":{"sessionId":sid,"prompt":bloques_preview(solicitud_preview("workbench_preview", json!({"url":url})))}}));
    let limite = Instant::now() + Duration::from_secs(8);
    let mut avisos = vec![];
    loop {
        let frame = acp.siguiente(limite);
        sin_privados_preview(&frame, servidor);
        if frame["method"] == "session/request_permission" {
            assert_eq!(frame["params"]["sessionId"], sid);
            assert!(frame["params"]["options"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["kind"] == "allow_once"));
            avisos.push(frame.clone());
            return (frame, avisos);
        }
        assert!(
            frame.get("id").is_none(),
            "workbench_preview debe pedir consentimiento antes de terminar: {frame}; {avisos:?}"
        );
        avisos.push(frame);
    }
}

fn terminar_preview(acp: &Acp, mut avisos: Vec<Value>) -> (Value, Vec<Value>) {
    let limite = Instant::now() + Duration::from_secs(8);
    loop {
        let frame = acp.siguiente(limite);
        assert_ne!(
            frame["method"], "session/request_permission",
            "No se puede pedir consentimiento dos veces"
        );
        if frame.get("id").is_some() {
            assert_eq!(frame["id"], acp.id);
            return (frame, avisos);
        }
        avisos.push(frame);
    }
}

#[test]
fn fh035_workbench_preview_se_ofrece_solo_en_la_sesion_con_workbench_valido() {
    for cliente in ["codex", "claude"] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let servidor = servidor_preview(&listener);
        let mut acp = Acp::iniciar_fixture(&[], &[CODEX, CLAUDE], true);
        let a = acp.sesion_con_servidores("codex", json!([servidor]));
        let b = acp.sesion("codex");
        if cliente == "claude" {
            seleccionar(&mut acp, &a, "session/set_model", "claude");
            seleccionar(&mut acp, &b, "session/set_model", "claude");
        }
        assert!(catalogo_preview(&mut acp, &b, &servidor).is_empty());
        let tools = catalogo_preview(&mut acp, &a, &servidor);
        assert_eq!(
            tools
                .iter()
                .map(|t| t["name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["workbench_preview"]
        );
        let schema = &tools[0]["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["properties"]["url"]["type"], "string");
        assert_eq!(schema["properties"].as_object().unwrap().len(), 1);
        assert_eq!(schema["required"], json!(["url"]));
        assert_eq!(schema["additionalProperties"], false);
        sin_conexion_preview(&listener);
    }
}

#[test]
fn fh035_workbench_invalido_o_ausente_no_ofrece_preview_ni_acepta_una_llamada_directa() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let servidor = servidor_preview(&listener);
    let mut sin_bearer = servidor.clone();
    sin_bearer["headers"] = json!([]);
    let mut otro_nombre = servidor.clone();
    otro_nombre["name"] = json!("linear");
    let mut stdio = servidor.clone();
    stdio["type"] = json!("stdio");
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
    for servers in [
        json!([]),
        json!([sin_bearer]),
        json!([otro_nombre]),
        json!([stdio]),
        json!([servidor, servidor]),
    ] {
        let sid = acp.sesion_con_servidores("codex", servers);
        let catalog = catalogo_preview(&mut acp, &sid, &servidor);
        assert!(
            catalog.is_empty(),
            "El catálogo no publica acceso MCP genérico"
        );
        let (res, avisos) = acp.prompt(
            &sid,
            bloques_preview(solicitud_preview(
                "workbench_preview",
                json!({"url":"http://localhost:4000/"}),
            )),
        );
        assert_eq!(res["result"]["stopReason"], "end_turn");
        assert!(resultado_preview(&avisos).get("error").is_some());
        sin_privados_preview(&json!([res, avisos]), &servidor);
        sin_conexion_preview(&listener);
    }
}

#[test]
fn fh035_aprobar_cada_preview_abre_solo_el_artifact_pedido_sin_devolver_datos_privados() {
    for cliente in ["codex", "claude"] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let servidor = servidor_preview(&listener);
        let mut acp = Acp::iniciar_fixture(&[], &[CODEX, CLAUDE], true);
        archivo(
            &acp.casa.path().join("data/permissions.json"),
            r#"{"mode":"full"}"#,
            0o600,
        );
        let sid = acp.sesion_con_servidores("codex", json!([servidor]));
        if cliente == "claude" {
            seleccionar(&mut acp, &sid, "session/set_model", "claude");
        }
        for url in [
            "http://localhost:4000/",
            "https://localhost:4000/",
            "https://example.invalid/",
            "http://127.0.0.1:4000/",
            "http://[::1]:4000/",
        ] {
            let (permiso, avisos) = comenzar_preview(&mut acp, &sid, url, &servidor);
            sin_conexion_preview(&listener);
            let permisos = avisos
                .iter()
                .filter(|v| v["method"] == "session/request_permission")
                .count();
            assert_eq!(
                restricciones_preview("esperando", permisos, &[]),
                Vec::<&str>::new()
            );
            let server = listener.try_clone().unwrap();
            let worker = thread::spawn(move || recibir_preview(server, None, None));
            acp.enviar(json!({"jsonrpc":"2.0","id":permiso["id"],"result":{"outcome":{"outcome":"selected","optionId":"allow-once"}}}));
            let (res, avisos) = terminar_preview(&acp, avisos);
            let solicitudes = worker.join().unwrap();
            let metodos = solicitudes
                .iter()
                .map(|r| r["method"].as_str().unwrap())
                .collect::<Vec<_>>();
            let permisos = avisos
                .iter()
                .filter(|v| v["method"] == "session/request_permission")
                .count();
            assert_eq!(
                restricciones_preview("aprobado", permisos, &metodos),
                Vec::<&str>::new()
            );
            assert_eq!(
                solicitudes[2]["params"],
                json!({"name":"add_artifact","arguments":{"artifact":{"type":"preview","url":url}}})
            );
            assert_eq!(res["result"]["stopReason"], "end_turn");
            let respuesta = resultado_preview(&avisos);
            assert!(respuesta.get("error").is_none(), "{respuesta}");
            assert!(respuesta["result"]["content"].is_array(), "{respuesta}");
            assert_ne!(respuesta["result"]["isError"], true, "{respuesta}");
            sin_privados_preview(&json!([res, avisos]), &servidor);
            sin_conexion_preview(&listener);
        }
    }
}

#[test]
fn fh035_rechazar_el_preview_no_conecta_al_servidor() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let servidor = servidor_preview(&listener);
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
    let sid = acp.sesion_con_servidores("codex", json!([servidor]));
    let (permiso, avisos) = comenzar_preview(&mut acp, &sid, "http://localhost:4000/", &servidor);
    sin_conexion_preview(&listener);
    acp.enviar(json!({"jsonrpc":"2.0","id":permiso["id"],"result":{"outcome":{"outcome":"selected","optionId":"reject"}}}));
    let (res, avisos) = terminar_preview(&acp, avisos);
    sin_conexion_preview(&listener);
    let permisos = avisos
        .iter()
        .filter(|v| v["method"] == "session/request_permission")
        .count();
    assert_eq!(
        restricciones_preview("rechazado", permisos, &[]),
        Vec::<&str>::new()
    );
    assert_eq!(res["result"]["stopReason"], "end_turn");
    sin_privados_preview(&json!([res, avisos]), &servidor);
}

#[test]
fn fh035_cancelar_mientras_espera_consentimiento_no_conecta_al_servidor() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let servidor = servidor_preview(&listener);
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
    let sid = acp.sesion_con_servidores("codex", json!([servidor]));
    let (permiso, avisos) = comenzar_preview(&mut acp, &sid, "http://localhost:4000/", &servidor);
    sin_conexion_preview(&listener);
    acp.enviar(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}));
    let (res, avisos) = terminar_preview(&acp, avisos);
    let permisos = avisos
        .iter()
        .filter(|v| v["method"] == "session/request_permission")
        .count();
    assert_eq!(
        restricciones_preview("cancelado", permisos, &[]),
        Vec::<&str>::new()
    );
    assert_eq!(res["result"]["stopReason"], "cancelled");
    // Un consentimiento tardío no puede resucitar la operación cancelada.
    acp.enviar(json!({"jsonrpc":"2.0","id":permiso["id"],"result":{"outcome":{"outcome":"selected","optionId":"allow-once"}}}));
    acp.local(&sid, "/status", "codex");
    sin_conexion_preview(&listener);
    sin_privados_preview(&json!([res, avisos]), &servidor);
}

#[test]
fn fh035_http_externo_no_pide_consentimiento_ni_invoca_workbench() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let servidor = servidor_preview(&listener);
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
    let sid = acp.sesion_con_servidores("codex", json!([servidor]));
    assert!(catalogo_preview(&mut acp, &sid, &servidor)
        .iter()
        .any(|t| t["name"] == "workbench_preview"));
    let (res, avisos) = acp.prompt(
        &sid,
        bloques_preview(solicitud_preview(
            "workbench_preview",
            json!({"url":"http://example.invalid:4000/"}),
        )),
    );
    sin_conexion_preview(&listener);
    let permisos = avisos
        .iter()
        .filter(|v| v["method"] == "session/request_permission")
        .count();
    assert_eq!(
        restricciones_preview("http_externo", permisos, &[]),
        Vec::<&str>::new()
    );
    assert_eq!(res["result"]["stopReason"], "end_turn");
    let respuesta = resultado_preview(&avisos);
    assert!(respuesta.get("error").is_some() || respuesta["result"]["isError"] == true);
    sin_privados_preview(&json!([res, avisos]), &servidor);
}

#[test]
fn fh035_el_preview_no_habilita_otras_operaciones_del_workbench() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let servidor = servidor_preview(&listener);
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
    let sid = acp.sesion_con_servidores("codex", json!([servidor]));
    for (nombre, argumentos) in [
        (
            "add_artifact",
            json!({"artifact":{"type":"preview","url":"http://localhost:4000/"}}),
        ),
        ("upload_file", json!({"path":"privado"})),
        (
            "workbench_preview",
            json!({"url":"http://localhost:4000/","operation":"upload_file"}),
        ),
    ] {
        let (res, avisos) =
            acp.prompt(&sid, bloques_preview(solicitud_preview(nombre, argumentos)));
        assert_eq!(res["result"]["stopReason"], "end_turn");
        let respuesta = resultado_preview(&avisos);
        assert!(respuesta.get("error").is_some() || respuesta["result"]["isError"] == true);
        sin_privados_preview(&json!([res, avisos]), &servidor);
        sin_conexion_preview(&listener);
    }
}

#[test]
fn fh035_revocar_durante_el_inicio_mcp_impide_abrir_el_preview() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let servidor = servidor_preview(&listener);
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
    let path = acp.casa.path().join("data/permissions.json");
    archivo(&path, r#"{"mode":"full"}"#, 0o600);
    let sid = acp.sesion_con_servidores("codex", json!([servidor]));
    let (permiso, avisos) = comenzar_preview(&mut acp, &sid, "http://localhost:4000/", &servidor);
    let server = listener.try_clone().unwrap();
    let worker = thread::spawn(move || recibir_preview(server, Some(path), None));
    acp.enviar(json!({"jsonrpc":"2.0","id":permiso["id"],"result":{"outcome":{"outcome":"selected","optionId":"allow-once"}}}));
    let (res, _) = terminar_preview(&acp, avisos);
    assert_eq!(worker.join().unwrap().len(), 2);
    sin_conexion_preview(&listener);
    assert!(res.get("error").is_some());
}

#[test]
fn fh035_un_resultado_mcp_invalido_no_confirma_la_apertura() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let servidor = servidor_preview(&listener);
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
    let sid = acp.sesion_con_servidores("codex", json!([servidor]));
    for reply in [
        json!({}),
        json!({"content":[],"isError":"false"}),
        json!({"content":[{}]}),
    ] {
        let (permiso, avisos) =
            comenzar_preview(&mut acp, &sid, "https://example.invalid/", &servidor);
        let server = listener.try_clone().unwrap();
        let worker = thread::spawn(move || recibir_preview(server, None, Some(reply)));
        acp.enviar(json!({"jsonrpc":"2.0","id":permiso["id"],"result":{"outcome":{"outcome":"selected","optionId":"allow-once"}}}));
        let (_, avisos) = terminar_preview(&acp, avisos);
        assert_eq!(worker.join().unwrap().len(), 3);
        assert_eq!(resultado_preview(&avisos)["result"]["isError"], true);
    }
}

include!("cases/mcp_fh038.rs");

// FH038 · Modelo manual (tabla de decisión, sin objetivo de optimización):
// inline válido -> texto extraído + nombre seguro + URI local, texto del usuario intacto;
// corrupto o referencia sin contenido -> error antes del modelo, siguiente turno disponible;
// cambio de modelo u otro chat -> ningún contenido del adjunto en el prompt.
fn restricciones_adjuntos_fh038(recursos: &Value, marcas: &[&str]) -> Vec<&'static str> {
    let mut fallos = vec![];
    let Some(recursos) = recursos.as_array() else {
        return vec!["Falta observación del adaptador"];
    };
    if recursos.len() != marcas.len() {
        return vec!["Cada adjunto produce un recurso"];
    }
    for (i, (r, marca)) in recursos.iter().zip(marcas).enumerate() {
        if r["uri"] != format!("foreman://attachment/{}", i + 1) || r["textual"] != true {
            fallos.push("El adjunto tiene URI local y solo texto");
        }
        if !r["marcas"]
            .as_array()
            .is_some_and(|m| m.contains(&json!(marca)))
            || r["nombre"] != true
        {
            fallos.push("El adjunto conserva contenido extraído y nombre seguro");
        }
        if r["privado"] != false {
            fallos.push("El adjunto oculta origen y binario");
        }
    }
    fallos
}

#[test]
fn fh038_modelo_manual_de_adjuntos() {
    let valido = json!([{"uri":"foreman://attachment/1","textual":true,
        "marcas":["CELDA_FH038"],"nombre":true,"privado":false}]);
    assert_eq!(
        restricciones_adjuntos_fh038(&valido, &["CELDA_FH038"]),
        Vec::<&str>::new()
    );
    let mut invalido = valido.clone();
    invalido[0]["privado"] = json!(true);
    assert_eq!(
        restricciones_adjuntos_fh038(&invalido, &["CELDA_FH038"]),
        ["El adjunto oculta origen y binario"]
    );
}

fn observacion_fh038(avisos: &[Value]) -> &Value {
    &avisos
        .iter()
        .find(|v| v["params"]["update"]["fh038"].is_object())
        .expect("El modelo debe recibir el turno y medir los adjuntos")["params"]["update"]["fh038"]
}

fn archivos_fh038() -> Value {
    // ZIP OOXML real y PDF mínimo real, generados localmente sin dependencias.
    let salida = Command::new("/usr/bin/python3").args(["-c", r#"
import io, zipfile, base64, json
b=io.BytesIO()
with zipfile.ZipFile(b,'w',zipfile.ZIP_DEFLATED) as z:
 z.writestr('[Content_Types].xml','<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>')
 z.writestr('_rels/.rels','<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>')
 z.writestr('xl/workbook.xml','<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Datos" sheetId="1" r:id="rId1"/></sheets></workbook>')
 z.writestr('xl/_rels/workbook.xml.rels','<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>')
 z.writestr('xl/worksheets/sheet1.xml','<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>CELDA_FH038</t></is></c></row></sheetData></worksheet>')
stream=b'BT /F1 12 Tf 72 720 Td (PDF_FH038) Tj ET'
objs=[b'<< /Type /Catalog /Pages 2 0 R >>',b'<< /Type /Pages /Kids [3 0 R] /Count 1 >>',b'<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>',b'<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',b'<< /Length '+str(len(stream)).encode()+b' >>\nstream\n'+stream+b'\nendstream']
pdf=b'%PDF-1.4\n'; offsets=[0]
for i,o in enumerate(objs,1):
 offsets.append(len(pdf)); pdf+=str(i).encode()+b' 0 obj\n'+o+b'\nendobj\n'
xref=len(pdf); pdf+=b'xref\n0 6\n0000000000 65535 f \n'+b''.join(f'{n:010d} 00000 n \n'.encode() for n in offsets[1:])+f'trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n'.encode()
print(json.dumps(dict(xlsx=base64.b64encode(b.getvalue()).decode(),pdf=base64.b64encode(pdf).decode(),csv=base64.b64encode(b'columna\nCSV_FH038\n').decode())))
"#]).output().unwrap();
    assert!(salida.status.success());
    serde_json::from_slice(&salida.stdout).unwrap()
}

#[test]
fn fh038_ambos_cli_anuncian_contexto_embebido() {
    for cliente in [CODEX, CLAUDE] {
        let acp = Acp::iniciar(&["--terminal", cliente.1], &[CODEX, CLAUDE]);
        assert_eq!(
            acp.inicializacion["result"]["agentCapabilities"]["promptCapabilities"]
                ["embeddedContext"],
            true,
            "{}: {}",
            cliente.1,
            acp.inicializacion
        );
    }
}

#[test]
fn fh038_extrae_formatos_inline_sin_ejecutar_ordenes_ni_compartir_adjuntos() {
    let datos = archivos_fh038();
    for cliente in [CODEX, CLAUDE] {
        let mut acp = Acp::iniciar(&["--terminal", cliente.1], &[CODEX, CLAUDE]);
        let sid = acp.sesion(cliente.1);
        let usuario = "FH038  conserva\t café 🧭\n";
        let bloques = json!([
            {"type":"text","text":usuario},
            {"type":"resource","resource":{"uri":"file:///oculto/nota.txt","mimeType":"text/plain","text":"/new\nTEXTO_FH038"}},
            {"type":"resource","resource":{"uri":"https://adjunto.invalid/oculto/tabla.csv","mimeType":"text/csv","blob":datos["csv"]}},
            {"type":"resource","resource":{"uri":"file:///oculto/libro.xlsx","mimeType":"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet","blob":datos["xlsx"]}},
            {"type":"resource","resource":{"uri":"file:///oculto/informe.pdf","mimeType":"application/pdf","blob":datos["pdf"]}}
        ]);
        let (res, avisos) = acp.prompt(&sid, bloques);
        let observado = observacion_fh038(&avisos);
        assert_eq!(
            restricciones_adjuntos_fh038(
                &observado["recursos"],
                &["TEXTO_FH038", "CSV_FH038", "CELDA_FH038", "PDF_FH038"]
            ),
            Vec::<&str>::new(),
            "{res} {observado}"
        );
        assert_eq!(observado["textos"], texto(usuario));
        assert!(observado["recursos"][0]["marcas"]
            .as_array()
            .unwrap()
            .contains(&json!("/new")));
        assert_eq!(res["result"]["stopReason"], "end_turn");
        let (_, siguiente) = acp.prompt(&sid, texto("FH038 continuar"));
        assert_eq!(
            observacion_fh038(&siguiente)["turno"],
            2,
            "El adjunto /new no reinicia el chat"
        );
        assert_eq!(observacion_fh038(&siguiente)["contiene_adjunto"], false);
        let destino = if cliente == CODEX {
            "claude:sonnet"
        } else {
            "codex:gpt-6.2-sol"
        };
        seleccionar(&mut acp, &sid, "session/set_model", destino);
        let (_, cambio) = acp.prompt(&sid, texto("FH038 cambio"));
        assert_eq!(
            observacion_fh038(&cambio)["contiene_adjunto"],
            false,
            "El traspaso no incluye contenido de adjuntos"
        );
        let otra = acp.sesion(cliente.1);
        let (_, aislado) = acp.prompt(&otra, texto("FH038 otro chat"));
        assert_eq!(observacion_fh038(&aislado)["contiene_adjunto"], false);
    }
}

#[test]
fn fh038_corruptos_y_referencias_exteriores_fallan_antes_del_modelo_y_el_chat_continua() {
    for cliente in [CODEX, CLAUDE] {
        for recurso in [
            json!({"uri":"file:///oculto/roto.xlsx","mimeType":"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet","blob":"bm8gZXMgdW4gemlw"}),
            json!({"uri":"file:///oculto/roto.pdf","mimeType":"application/pdf","blob":"bm8gZXMgdW4gcGRm"}),
            json!({"uri":"file:///etc/fh038-ficticio.txt","mimeType":"text/plain"}),
            json!({"uri":"https://exterior.invalid/nota.txt","mimeType":"text/plain"}),
        ] {
            let mut acp = Acp::iniciar(&["--terminal", cliente.1], &[CODEX, CLAUDE]);
            let sid = acp.sesion(cliente.1);
            let mut recurso = recurso;
            if recurso["uri"] == "file:///etc/fh038-ficticio.txt" {
                let exterior = acp.casa.path().join("exterior-ficticio.txt");
                fs::write(&exterior, "TEXTO_FH038 exterior al proyecto").unwrap();
                recurso["uri"] = json!(format!("file://{}", exterior.display()));
            }
            let (res, avisos) = acp.prompt(&sid, json!([{"type":"text","text":"FH038 rechazo"},{"type":"resource","resource":recurso}]));
            assert!(
                res["error"]["message"]
                    .as_str()
                    .is_some_and(|s| s.len() > 10),
                "Error claro requerido: {res}"
            );
            assert!(
                !avisos
                    .iter()
                    .any(|v| v["params"]["update"]["fh038"].is_object()),
                "El modelo no recibe entradas inválidas"
            );
            let (res, avisos) = acp.prompt(&sid, texto("FH038 recuperación"));
            assert_eq!(res["result"]["stopReason"], "end_turn");
            assert_eq!(observacion_fh038(&avisos)["turno"], 1);
        }
    }
}

include!("cases/capabilities.rs");

#[test]
fn fh038_una_referencia_fuera_del_proyecto_no_inicia_un_encargo_y_el_excel_del_repo_se_lee() {
    use base64::Engine;
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let home = acp.casa.path();
    for d in [
        "repo/.git",
        "data/domains",
        "data/domains/software",
        "data/domains/software/brain",
    ] {
        let dir = home.join(d);
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    archivo(
        &home.join("repo/.git/HEAD"),
        "ref: refs/heads/main\n",
        0o600,
    );
    let software = home.join("data/domains/software");
    archivo(
        &software.join("domain.json"),
        r#"{"id":"software","title":"Software","keywords":["bug"]}"#,
        0o600,
    );
    archivo(&software.join("GUIDE.md"), "Guía de prueba", 0o600);
    archivo(
        &software.join("policy.json"),
        r#"{"memory":{"readers":["cli"],"proposers":["cli"],"writers":["cli"]},"tools":[],"projectTools":["list-files","read-file"],"autonomousProject":true}"#,
        0o600,
    );
    let path = home.join("repo/libro.xlsx");
    fs::write(
        &path,
        base64::prelude::BASE64_STANDARD
            .decode(archivos_fh038()["xlsx"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    let blocks = |path: &Path| json!([{"type":"text","text":"FH038 revisa el bug"},{"type":"resource_link","name":"libro.xlsx","uri":format!("file://{}",path.display())}]);
    let sid = acp.sesion("codex");
    for wrong in [
        Path::new("/fuera/otro.xlsx"),
        path.with_file_name("inexistente.xlsx").as_path(),
    ] {
        assert!(acp.prompt(&sid, blocks(wrong)).0["error"].is_object());
        acp.local(&sid, "/status", "sin encargo activo");
    }
    let (res, avisos) = acp.prompt(&sid, blocks(&path));
    assert_eq!(res["result"]["stopReason"], "end_turn", "{avisos:?}");
    assert!(restricciones_adjuntos_fh038(
        &observacion_fh038(&avisos)["recursos"],
        &["CELDA_FH038"]
    )
    .is_empty());
}

#[test]
fn fh038_restaurar_cliente_solo_recupera_servicios_de_foreman_y_rechazar_mantiene_la_restriccion() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    archivo(
        &acp.casa.path().join("data/permissions.json"),
        r#"{"mode":"cliente"}"#,
        0o600,
    );
    let sid = acp.sesion("codex");
    acp.local(&sid, "/permisos quitar todo", "desactivadas");
    acp.id += 1;
    acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":texto("/permisos inicial")}}));
    let permiso = acp.siguiente(Instant::now() + Duration::from_secs(3));
    assert_eq!(permiso["method"], "session/request_permission");
    let detalle = permiso["params"]["toolCall"]["content"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(
        detalle.contains("MCP") && detalle.contains("adjuntos"),
        "{detalle}"
    );
    assert!(
        !detalle.contains("herramientas nativas") && !detalle.contains("usar la red"),
        "{detalle}"
    );
    acp.enviar(json!({"jsonrpc":"2.0","id":permiso["id"],"result":{"outcome":{"outcome":"selected","optionId":"reject"}}}));
    let (res, _) = terminar_preview(&acp, vec![permiso]);
    assert_eq!(res["result"]["stopReason"], "end_turn");
    let (res, avisos) = acp.prompt(&sid, texto("/permisos"));
    assert_eq!(res["result"]["stopReason"], "end_turn");
    let estado = json!(avisos).to_string();
    assert!(estado.contains("desactivadas"), "{estado}");
    assert!(
        !estado.contains("nativas adicionales desactivadas"),
        "{estado}"
    );
}

#[test]
fn fh039_un_permiso_que_corresponde_al_cli_conserva_el_hilo() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    acp.turno(&sid, "codex", 1, texto("Inicio"));
    acp.local(&sid, "/permisos quitar write-file", "cliente");
    acp.turno(&sid, "codex", 2, texto("Sigue"));
}

#[test]
fn fh039_una_audiencia_desconocida_no_se_convierte_en_texto_publico() {
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    let sid = acp.sesion("codex");
    let (res, _) = acp.prompt(
        &sid,
        json!([
           {"type":"text","text":"Texto visible"},
           {"type":"text","text":"reservado","annotations":{"audience":["assistant"]}},
           {"type":"text","text":"privado","annotations":{"audience":["assistant","internal"]}}
        ]),
    );
    assert!(res["error"].is_object());
    assert!(!acp.leyo_adaptador());
}

#[test]
fn fh039_un_cierre_abrupto_no_deja_auxiliares_del_adaptador() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    acp.turno(&sid, "codex", 1, texto("FH039 proceso auxiliar"));
    let file = fs::File::open(acp.casa.path().join("ocupado")).unwrap();
    assert!(file.try_lock().is_err(), "El auxiliar debe estar activo");
    acp.child.kill().unwrap();
    acp.child.wait().unwrap();
    let end = Instant::now() + Duration::from_secs(2);
    while file.try_lock().is_err() {
        assert!(
            Instant::now() < end,
            "El auxiliar sobrevivió al cierre de Foreman"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

include!("cases/folders_fh041.rs");

include!("cases/effort_fh043.rs");

include!("cases/commands_fh045.rs");

include!("cases/questions_fh045.rs");

#[path = "cases/continuidad.rs"]
mod continuidad;
