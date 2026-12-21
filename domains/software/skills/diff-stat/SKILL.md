# Contar cambios de un diff

Cuenta líneas agregadas y eliminadas dentro de hunks de un diff unificado de un archivo. No devuelve su contenido.

Ejemplo de entrada
```json
{"patch":"@@ -1 +1 @@\n-viejo\n+nuevo\n"}
```

Elimina secretos y contenido sensible antes de enviar el parche.
Verifica added=1 y removed=1 para el ejemplo y que los conteos del encabezado coincidan con el hunk. Se rechazan binarios, parches sin hunk y varios archivos. Máximo 2000 líneas, sujeto al límite local.
