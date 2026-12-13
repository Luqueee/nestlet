# Plan: probar un bundle macOS en una segunda máquina

Pregunta a responder: ¿un bundle construido en la máquina A restaura en la máquina B en pocos segundos, y con qué diferencias de CPU falla? Hasta ahora solo se ha probado en una máquina (Ryzen 7 9700X, Linux 7.3.8, QEMU 11.1.4).

## 0. Qué anotar de cada máquina (antes de empezar)

```sh
lscpu | grep -E 'Model name|Vendor|Flags' | cut -c1-200   # vendor y modelo; guarda también los flags completos
uname -r; qemu-system-x86_64 --version | head -1
cat /sys/module/kvm/parameters/ignore_msrs; ls -l /dev/kvm
free -m | awk 'NR==2{print "disponible MB:",$7}'; df -h .
```

Criterio de elegir B: la prueba que más informa es una CPU **distinta** de A (otro fabricante o generación). Una CPU idéntica solo prueba la copia. Si hay varias, probar en este orden: misma familia, mismo fabricante con otra generación, otro fabricante.

## 1. Preparar B

1. Misma versión de QEMU que A (`QEMU emulator version 11.1.4`). Si difiere, el manifiesto debe rechazar el bundle: eso es el primer resultado a registrar, y después se repite con el QEMU correcto.
2. `echo Y | sudo tee /sys/module/kvm/parameters/ignore_msrs` (no persiste tras reiniciar).
3. Rust 1.99.1 y el checkout de `main` para los tests; `protoc` en `PROTOC`.
4. 8 GB de memoria libre como mínimo y 30 GB de disco.

## 2. Copiar el bundle (el disco base es disperso: 64 GiB aparentes)

```sh
rsync -aS --info=progress2 A:/ruta/bundle-b5/ /ruta/bundle-b5/   # anota el tiempo y el tamaño real en disco
```

Comprobar integridad en B, sin imprimir el contenido del manifiesto (lleva la clave SMC):

```sh
python3 - <<'EOF'
import hashlib, json, os
b = "/ruta/bundle-b5"; m = json.load(open(f"{b}/manifest.json"))
for k in ("base_disk","golden_overlay","loader_disk","firmware_code","firmware_vars","memory_state"):
    e = m[k]; h = hashlib.sha256()
    with open(f"{b}/{e['path']}","rb") as f:
        while c := f.read(1<<24): h.update(c)
    print(k, "OK" if h.hexdigest()==e["sha256"] and os.path.getsize(f"{b}/{e['path']}")==e["size"] else "MISMATCH")
EOF
```

## 3. Pruebas, en este orden (parar en la primera que falle y registrar la salida)

| # | Prueba | Comando | Esperado |
| --- | --- | --- | --- |
| 1 | Rechazo por versión de QEMU | `start_macos` con otra versión (opcional, solo si B difiere) | error que cita ambas versiones |
| 2 | Restauración y control | `NESTLET_MACOS_BUNDLE=/ruta/bundle-b5 cargo +1.99.1 test -p nestlet-runtime --lib start_macos_restores -- --ignored --nocapture` | `ready after` en segundos, comando ok, reloj ≤3 s |
| 3 | Repetibilidad | la misma prueba 5 veces seguidas | 5 de 5 |
| 4 | Conformance | `NESTLET_MACOS_BUNDLE=/ruta/bundle-b5 cargo +1.99.1 test -p nestlet-runtime --test conformance macos_conformance -- --ignored --nocapture` | pasa |
| 5 | Primer arranque en frío de caché | `sync; echo 3 \| sudo tee /proc/sys/vm/drop_caches` y repetir la 2 | anotar el tiempo: es el caso de «recién descargado» |
| 6 | Servicio completo | `StartMacos` por gRPC (`start_macos_runs_a_guest_command_through_the_host_service`, ignorada) | exit 0 |
| 7 | Arranque en frío (independiente del estado) | `boot-check.py` con `--disk golden.qcow2 --disk-format qcow2 --loader oc.raw --code code.fd --vars vars.fd --smc-osk "$(python3 -c 'import json;print(json.load(open("manifest.json"))["smc_osk"])')"` | picker PASS y agente PASS |

La 7 valida el disco en B aunque el estado de memoria no restaure; sirve para distinguir «CPU incompatible con el estado» de «bundle roto».

## 4. Cómo interpretar un fallo

| Síntoma | Lo más probable | Siguiente paso |
| --- | --- | --- |
| Rechazo por versión de QEMU | build distinto | instalar el mismo build |
| `ignore_msrs`/`/dev/kvm` | precondición del host | arreglar el host |
| QEMU no acepta el estado (error de migración) | CPU o flags incompatibles con el modelo guardado | registrar mensaje y flags de A y B; probar otro modelo de CPU solo reconstruyendo el bundle |
| Restaura pero el guest se cuelga o reinicia; la 7 pasa | estado de CPU incompatible | igual que arriba; confirma que hace falta un bundle por tipo de CPU |
| La 7 también falla | disco, firmware o picker | comparar con A; revisar la plantilla del picker del script |
| Restaura, pero >10 s | I/O o falta de memoria | repetir con la memoria libre ≥8 GB y registrar el disco |

## 5. Resultado a entregar

Una tabla por máquina con: CPU, kernel, QEMU, memoria libre, tiempo de copia, resultado de 1–7 y tiempos de la 2, 3 y 5, más el mensaje literal de cualquier fallo. Sin extrapolar: una máquina más solo demuestra esa máquina.

No incluye ninguna afirmación de licencia: mover una imagen de macOS entre máquinas queda bajo las condiciones de Apple y es decisión del usuario.
