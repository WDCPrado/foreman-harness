# Verificar agenda

Cuenta pares de citas que se solapan en un recurso durante el mismo día, con horas HH:MM de 24 horas.

Ejemplo de entrada
```json
{"slots":[{"start":"09:00","end":"09:30"},{"start":"09:30","end":"10:00"}]}
```

Envía solo horarios, sin pacientes ni identificadores.
Verifica count=2 y conflicts=0 para el ejemplo. Las citas contiguas no se solapan. El fin debe ser posterior al inicio. Máximo 200 citas, sujeto al límite local.
