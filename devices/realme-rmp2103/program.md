# Programa: arrancar Cheip OS en la realme Pad RMP2103

Este fichero dice como se hacen los experimentos. Se cambia poco. El trabajo
diario esta en `experimentos.md` y en `primer-arranque-serie.md`.

## Meta

Que el cargador (`lk`) cargue nuestra imagen y que el kernel llegue a algo
util: pantalla, red USB o adb. Un solo criterio medible por experimento.

## La medida, en tres pasos

Cada experimento responde a estas tres preguntas, en este orden:

1. **Cabecera**: `lk` lee la cabecera de la imagen. Se mira el `expdb`:
   no debe salir `ASSERT ... g_boot_info.hdr_loaded`.
2. **Kernel**: `lk` salta al kernel. Se mira el `expdb`: no debe salir
   `panic` ni un reinicio inmediato.
3. **Servicio**: aparece adb, o la red USB, en 150 s.

Se apunta el primer paso que falla. Ese numero es la nota del experimento.

## Reglas del bucle

- **Un cambio por experimento.** Si cambian dos cosas y falla, no se sabe
  cual fue.
- **Trinquete**: si la nota sube, el cambio se queda. Si no sube, se revierte.
  No se acumulan cambios sin medir.
- **Todo se apunta** en `experimentos.md`, tambien lo que falla.
- **Nunca se borra un volcado.** Cada lectura va a un fichero nuevo.
- **Antes de escribir en la tablet, se avisa.** El usuario decide.
- **La vuelta atras siempre esta lista** antes de escribir: `boot` de
  fabrica, `recovery` de fabrica, `vbmeta` original.
- **No se tocan los botones del usuario.** Un vigilante mira el USB.

## Como se lanza

```sh
# Un experimento en la particion boot (por defecto)
./tools/probar-arranque.sh imagen.img

# Lo mismo en la particion recovery
PART=recovery ./tools/probar-arranque.sh imagen.img
```

El guion hace todo: escribe con `dd` y root, comprueba la cabecera, reinicia,
espera adb, y si no arranca llama a `tools/vigilar-brom.sh`, lee el `expdb` y
deja la imagen de fabrica.

## Lo aprendido y ya fijado

- `fastboot flash recovery` contesta `OKAY` pero **no escribe** en esta
  tablet. Se escribe con `dd` desde Android con root, y se comprueba leyendo.
- `adb reboot recovery` y `fastboot reboot recovery` no llegan al cargador.
  La `recovery` solo se abre desde el menu de `lk` (los dos volumenes).
- Despues de cada reinicio hay que **quitar y poner el cable USB** para que
  el PC vea la tablet.
- La `vbmeta` de la comunidad quita `Magic is incorrect` y hace que `lk`
  lea los 32 MB de la imagen. Se queda puesta.
- Con `vbmeta` legible, el fallo se mueve al `dtb` de dentro de la imagen
  (`ufdt_apply_overlay() failed`).

## Lo que no se hace

- Escribir en `boot` o `recovery` sin avisar.
- Tocar `shell/` para este dispositivo: las diferencias van en
  `devices/realme-rmp2103/`.
- Guardar blobs del vendedor en el repositorio.
