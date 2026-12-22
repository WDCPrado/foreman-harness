//! Solo comandos del canal. Ninguna acción de inferencia llega a este módulo.
use super::*;

impl Session {
    fn permission_job(&self) -> Result<Value> {
        ensure!(
            clients(&self.home)?.contains(&self.model),
            "Cliente deshabilitado"
        );
        if self.work.is_some() {
            self.active()
        } else {
            Ok(json!({"domains":self.route("",self.selected.as_ref())?}))
        }
    }

    pub(super) fn permissions(&self) -> Result<String> {
        let job = self.permission_job()?;
        let access = self.catalog(&job, &self.disabled)?;
        let mut mode = if self.native_enabled() {
            "Permisos · Servicios de Foreman\nCada CLI gestiona sus propias herramientas, permisos y acceso a la red.".to_owned()
        } else {
            format!("Permisos · {}", access.mode.label())
        };
        if self.disabled.contains("session-mcp") {
            mode.push_str("\nConexiones MCP de la sesión y descargas desactivadas.");
        }
        if self.work.is_none() && self.selected.is_none() && job["domains"] == json!([]) {
            return Ok(format!("{mode}\nSin encargo. Usa /new software y luego /permisos para consultar la política antes de empezar."));
        }
        let mut lines = vec![
            mode,
            format!(
                "{} · {} · {}",
                client_label(&self.model),
                job["step"].as_str().unwrap_or("vista previa sin etapa"),
                if access.automatic.is_empty() {
                    "permiso por operación"
                } else if access.autonomous && !self.native_enabled() {
                    "autonomía en el repo activo"
                } else {
                    "autonomía local"
                }
            ),
        ];
        let entries = access.tools.as_object().context("Catálogo inválido")?;
        if entries.is_empty() {
            lines.push(
                "Sin dominios asignados. Usa /new software para iniciar otro encargo de código."
                    .into(),
            );
        }
        for (id, tools) in entries {
            let names = tools
                .as_array()
                .context("Lista inválida")?
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!(
                "{id} · {}",
                if names.is_empty() {
                    "sin herramientas"
                } else {
                    &names
                }
            ));
        }
        for id in entries.keys() {
            let local = access
                .automatic
                .iter()
                .filter(|(d, _)| d == id)
                .map(|(_, tool)| tool.as_str())
                .collect::<Vec<_>>();
            if !local.is_empty() {
                lines.push(format!("Sin confirmación en {id} · {}", local.join(", ")));
            }
        }
        if let Some(tools) = access.tools["software"].as_array() {
            let state = |name: &str| {
                if tools.iter().any(|v| v == name) {
                    "disponible"
                } else {
                    "deshabilitado"
                }
            };
            if self.native_enabled() {
                lines.push(format!(
                    "Lectura de adjuntos del proyecto por Foreman · {}",
                    state("read-file")
                ));
            } else {
                lines.push(format!(
                    "Solo repo activo · listar {} · leer {} · editar {}",
                    state("list-files"),
                    state("read-file"),
                    state("write-file")
                ));
            }
            if access.note.is_some() {
                lines.push(
                    "Notas técnicas del repositorio activo en la memoria de Software.".into(),
                );
            }
            if tools.iter().any(|name| name == "project-shell") {
                lines.push("Los comandos de proyecto pueden modificar y borrar archivos de esta raíz, sin red. Solo se aplican si terminan con éxito.".into());
            }
        }
        if access.general.is_some() {
            lines.push(
                "Memoria general · solo lectura del índice. Las propuestas quedan en su dominio."
                    .into(),
            );
        }
        if !entries.is_empty() {
            lines.push("En esta conversación usa /permisos quitar <nombre|todo>, /permisos permitir <nombre> o /permisos inicial. Recuperar accesos requiere confirmación.".into());
        }
        Ok(lines.join("\n"))
    }

    pub(super) fn adjust(
        &mut self,
        arg: &str,
        cancel: &AtomicBool,
        permit: &mut Permission<'_>,
    ) -> Result<String> {
        let start = Instant::now();
        let job = self.permission_job()?;
        let base = self.catalog(&job, &BTreeSet::new())?;
        let names_for = |access: &Access| -> BTreeSet<String> {
            access
                .tools
                .as_object()
                .into_iter()
                .flat_map(|v| v.values())
                .filter_map(Value::as_array)
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        };
        if base.tools.as_object().is_none_or(|v| v.is_empty()) && !self.native_enabled() {
            return Ok("Comando no disponible. Selecciona un dominio.".into());
        }
        let names = names_for(&base);
        let mut next = self.disabled.clone();
        let args = arg.split_whitespace().collect::<Vec<_>>();
        let actions: &[&str] = if self.native_enabled() {
            &["read-file"]
        } else {
            PROJECT_ACTIONS
        };
        let restoring = match args.as_slice() {
            ["quitar" | "permitir", name]
                if PROJECT_ACTIONS.contains(name) && !actions.contains(name) =>
            {
                return Ok("En esta sesión el cliente gestiona los archivos y comandos. Ajusta ese permiso en el cliente.".into());
            }
            ["quitar", "todo"] => {
                // También las que puedan aparecer al cambiar de etapa, cliente o dominio.
                next.extend(
                    actions
                        .iter()
                        .copied()
                        .chain(crate::specialties::tool_names())
                        .chain([
                            "project-note",
                            "general-read",
                            "memory-read",
                            "memory-propose",
                            "count-bytes",
                        ])
                        .map(str::to_owned),
                );
                next.extend(names.iter().cloned());
                if self.native_enabled() {
                    next.insert("session-mcp".to_owned());
                }
                false
            }
            ["quitar", name] if names.contains(*name) || actions.contains(name) => {
                next.insert((*name).to_owned());
                false
            }
            ["permitir", name] if names.contains(*name) => {
                next.remove(*name);
                true
            }
            ["inicial"] => {
                // Incluso los permisos retirados en etapas anteriores exigen confirmación.
                next.clear();
                true
            }
            _ => {
                return Ok("Comando no disponible. Revisa /permisos. Solo puedes restaurar accesos de la política local.".into());
            }
        };
        if next == self.disabled {
            return self.permissions();
        }
        let mut accepted = true;
        if restoring {
            let restored = self
                .disabled
                .difference(&next)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let after = self.catalog(&job, &next)?;
            let before = self.catalog(&job, &self.disabled)?;
            let extra = names_for(&after)
                .difference(&names_for(&before))
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let native = if self.disabled.contains("session-mcp") && !next.contains("session-mcp") {
                "Se reactivan los MCP de sesión con los permisos del cliente y los adjuntos de Linear con confirmación. "
            } else {
                ""
            };
            let detail=format!("{native}Durante esta conversación, incluyendo cambios de cliente y de dominio. Repositorio {}. Quitar restricciones de {restored}. Accesos que se recuperan ahora [{extra}]. Siguen vigentes las políticas locales. Las operaciones autónomas no volverán a pedir confirmación.",
                json!(self.root));
            accepted = permit(
                "permission-restore",
                "Foreman · Restaurar permisos en este chat",
                &visible_controls(&detail),
            )? && !cancel.load(Ordering::Acquire)
                && self.permission_job()? == job
                && self.catalog(&job, &BTreeSet::new())? == base;
        }
        if self.work.is_some() {
            flow::audit(
                &self.home,
                &job,
                &self.model,
                if restoring {
                    "permission_restore"
                } else {
                    "permission_remove"
                },
                None,
                start,
                if cancel.load(Ordering::Acquire) {
                    "cancelled"
                } else if accepted {
                    "ok"
                } else {
                    "blocked"
                },
            )?;
        }
        if !accepted || cancel.load(Ordering::Acquire) {
            return Ok("Se conservaron las restricciones de esta conversación.".into());
        }
        self.changes.push(if restoring {
            "Se restauraron permisos en esta conversación."
        } else {
            "Se retiraron permisos en esta conversación."
        });
        self.disabled = next;
        self.clear();
        self.permissions()
    }
}
