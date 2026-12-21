# Flujo de caja

Calcula ingresos, gastos, neto y cierre en unidades menores enteras i64.

Ejemplo de entrada
```json
{"currency":"CLP","opening":1000,"entries":[400,-100]}
```

Usa cifras agregadas, sin nombres ni cuentas.
Verifica que ingreso menos gasto sea el neto y apertura más neto sea el cierre. El ejemplo debe cerrar en 1300. Máximo 1000 movimientos, sujeto al límite local.
