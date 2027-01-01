# Primer arranque: plan

**Estado:** la imagen está lista y comprobada. **Nada flasheado.**

## 1. Qué hay listo

| Pieza | Valor |
|---|---|
| `boot-rmp2103-pmos.img` | 17.291.264 B (cabe en la partición de 33.554.432) |
| Kernel dentro | gzip, 16.214.911 B; `Image` 46.553.600 B, 0 errores y 0 avisos |
| DTB dentro | 54.149 B, con el panel y el táctil en `disabled` |
| Initramfs | 1.016.592 B, `/init` + busybox estático, imprime informe y deja shell |
| Vuelta atrás | `backups/.../firmware-A.05/boot.img` por **fastboot**, no por BROM |
| Log en RAM | comprobado: `/sys/fs/pstore` tiene un log de un arranque anterior |

## 2. El BROM no está disponible en esta tablet

| Hecho | Prueba |
|---|---|
| Vol+ y Vol− al conectar **no** abren el BROM: abren el menú de `lk` | vigilante de USB: nunca aparece `0E8D:0003` |
| `fastboot oem reboot-edl` | `unknown command` |
| `fastboot fetch` | no existe en este cargador |

Así que `mtkclient` no sirve aquí. Todo va por **adb** y **fastboot**, que sí
funcionan. La ventana de BROM que usamos el 13-dic salió porque la tablet
estaba en bucle de arranque, no por los botones.

## 3. Tres formas de probar, ordenadas por riesgo

| Opción | Escribe en la tablet | Vuelta atrás | Estado |
|---|---|---|---|
| `fastboot boot <imagen>` | **nada** | reiniciar y ya | **probado: no funciona en este `lk`** |
| `fastboot flash boot <imagen>` | solo la partición `boot` | `fastboot flash boot` con la de fábrica | pendiente |
| `dd` desde Android con root | solo la partición `boot` | el mismo `dd` con la de fábrica | pendiente |

Datos medidos con `fastboot getvar` (solo lectura): `unlocked: yes`,
`secure: no`, `partition-size:boot: 2000000`, `max-download-size: 0x8000000`.
Con el cargador desbloqueado, `fastboot flash boot` está permitido.

### `fastboot boot` está roto en este cargador (probado el 14-dic)

El cargador acepta la descarga y después no sabe arrancarla. Lo mismo con
nuestra imagen y con la de fábrica:

```
[7313] [fastboot: command buf]-[download:0107d800]-[len=17]
[7795] [Cmd process]-[buf:boot]-[lenBuf:]
[7800] boot image is NULL
[7800] panic (caller 0x4c425993): boot image decapsulate fail!
```

El segundo intento, con la `boot` de fábrica, repite el fallo:

```
[2960] [fastboot: command buf]-[download:02000000]-[len=17]
[3895] boot image is NULL
[3895] panic (caller 0x4c425993): boot image decapsulate fail!
```

Después del `panic` el chip se reinicia y arranca Android. **No se escribió
nada**: la partición `boot` sigue igual.

Así que la prueba sin escribir no existe en esta tablet. Queda `fastboot flash
boot` (el cargador está desbloqueado) o `dd` desde Android.

## 4. Vuelta atrás, sin BROM

| Situación | Qué hacer |
|---|---|
| Probé con `fastboot boot` | nada: al reiniciar vuelve el Android de siempre |
| Escribí la `boot` y no arranca | `adb reboot bootloader`, y `fastboot flash boot` con la de fábrica |
| Android no arranca pero `lk` sí | lo mismo: el menú de `lk` lleva a `fastboot` |
| Android arranca | `adb shell su 0 -c 'dd if=/sdcard/boot-fabrica.img of=/dev/block/by-name/boot'` |

Por qué no puede quedar muerta: solo escribimos la partición `boot`. El
PreLoader y `lk` no se tocan, así que el menú y `fastboot` siguen ahí siempre.
El BROM solo haría falta si se estropeasen `preloader` o `lk`, y eso no lo
vamos a escribir.

## 5. El registro: qué se puede leer y qué no

- **`pstore`**: los mensajes del kernel, en RAM, en `0x4d010000`. Ya está dentro
  de la imagen y probado en la tablet (un log de 262 KB de un arranque anterior).
  Guarda 262 KB: minutos, no horas.
- **`expdb`**: el PreLoader y `lk`, en la partición de 20 MB. Se lee por adb con
  `tools/leer-expdb.sh`. **No tiene log del kernel**: los 20 arranques guardados
  se cortan hacia los 357 ms.
- **UART**: el de fábrica existe (`console=ttyS0,921600n1`), pero los pads no
  están localizados. Sin cable serie, el arranque es ciego.

## 6. Paso a paso propuesto

0. Anotar el sha256 de la imagen y comprobar la de fábrica.
   ```
   sha256sum boot-rmp2103-pmos.img
   sha256sum "backups/.../firmware-A.05/boot.img"
   ```
1. Cargar la tablet al 100 %.
2. `adb reboot bootloader` y esperar a que `fastboot devices` la vea.
3. `fastboot boot boot-rmp2103-pmos.img` y esperar 150 s.
4. Mirar 60 s: pantalla, reinicio, o nada. Cronómetro en mano.
5. `fastboot reboot` (o el botón de encendido 12 s).
6. Leer `pstore` con `tools/leer-pstore.sh` y `expdb` con `tools/leer-expdb.sh`.

Si en el paso 3 sale `unknown command`, el cargador no tiene `fastboot boot`.
Entonces el plan B es `fastboot flash boot`, que sí está permitido
(`unlocked: yes`).

## 7. Cómo se lee el resultado

| Señal | Significado |
|---|---|
| Se queda en el logo de realme y no reinicia | El kernel no tomó el control: `lk`, cabecera o DTB |
| Reinicia cada 20-30 s | Arrancó y murió pronto, o `lk` rechaza la imagen |
| Pantalla negra, sin reinicios, USB con algo nuevo | Buen síntoma: el kernel vive |
| Nada en absoluto | Mirar `pstore` y `expdb`; sin eso no hay diagnóstico |

En el registro, por orden: `Booting Linux`, `Uncompressing`, `Kernel command
line`, `mtk-dsi`/`dsi0`, `panfrost`, `mmc0`, `Run /init as init process`.

## 8. Qué NO se espera de este primer arranque

- Que se vea algo en la pantalla: el panel está en `disabled` a propósito.
- Que haya sistema de ficheros: el initramfs no lleva raíz.
- Que funcione el táctil o la carga: GT9886 y SGM41510 están en `disabled`.
- Que haya Wi-Fi: el MT6631 no tiene driver en mainline.

## Resultado del primer intento real (14-dic, 22:10)

Se flasheo nuestra imagen y no arranco. El `lk` la carga y despues aborta:

```
[6915] [PROFILE] ::: lvl(1) load boot image takes 5021 ms
[6915] panic (caller 0x4c4233a5): ASSERT at
       (platform/common/boot/boot_info.c:554): g_boot_info.hdr_loaded
```

Paso tres veces y la tablet se reinicio. **La `boot` de fabrica la dejo
funcionando otra vez.**

### Primera hipotesis (la v2 la desmiente)

Se penso que la cabecera no valia para este cargador:

| campo | fabrica | nuestra |
|---|---|---|
| `kernel_addr` | `0x40080000` | `0x10008000` |
| `ramdisk_addr` | `0x47c80000` | `0x11000000` |
| `tags_addr` | `0x4bc80000` | `0x10000100` |
| `cmdline` | empieza por `bootopt=64S3,32N2,64N2` | no lleva `bootopt` |

Se penso que el `lk` saca de `bootopt=` si el kernel es de 64 bits, y que las
direcciones tenian que estar en la DRAM. **Se probo en la v2 y no era eso.**
La imagen v2 ya llevaba esos cambios y fallo con el mismo `panic`.

### Lo que se cambio en el `build-boot.sh`

1. `--kernel_offset 0x00080000` y `--base 0x40000000` (queda `0x40080000`).
2. `--ramdisk_offset 0x07c80000` (queda `0x47c80000`).
3. `--tags_offset 0x0bc80000` (queda `0x4bc80000`).
4. Poner `bootopt=64S3,32N2,64N2` al principio de la `cmdline`.

Esto se hizo en la v2. **No basto** (ver abajo). No lo damos por causa.

## Segundo intento: imagen v2 (14-dic, 23:05)

Se aplico el arreglo (direcciones de MTK y `bootopt` delante) y se flasheo
`boot-rmp2103-pmos-v2.img`. **Falla igual.**

```
[6918] [PROFILE] ::: lvl(1) load boot image takes 5021 ms
[6919] panic (caller 0x4c4233a5): ASSERT at
       (platform/common/boot/boot_info.c:554): g_boot_info.hdr_loaded
```

### Lo que ensena el `expdb`

De 20 arranques guardados, **los 7 que escriben `load boot image takes`
terminan todos en ese `panic`**. Los arranques buenos de fabrica **no**
escriben esa linea. O sea: nuestra imagen hace que el `lk` coja un camino
que no termina.

### Lo que ya NO es la causa

La cabecera v2 queda igual que la de fabrica salvo en cuatro cosas:

| campo | fabrica | v2 |
|---|---|---|
| `kernel_size` | 12.068.575 | 16.214.911 |
| `ramdisk_size` | 702.294 | 1.016.590 |
| `dtb_size` | 110.575 | 54.149 |
| `dtb_addr` | `0x4bc80000` | `0x41f00000` |

`kernel_addr`, `ramdisk_addr`, `tags_addr`, pagina y version ya coinciden.
Falta por probar `dtb_addr` igual al de fabrica (`--dtb_offset 0x0bc80000`).

## Tercera imagen: v3 (14-dic, 23:25)

Se anadio `--dtb_offset 0x0bc80000`, para que `dtb_addr` sea `0x4bc80000`
como en la de fabrica. La cabecera queda identica en todo lo que no es
contenido:

| campo | fabrica | v3 |
|---|---|---|
| pagina | 2048 | 2048 |
| version | 2 | 2 |
| `kernel_addr` | `0x40080000` | `0x40080000` |
| `ramdisk_addr` | `0x47c80000` | `0x47c80000` |
| `tags_addr` | `0x4bc80000` | `0x4bc80000` |
| `dtb_addr` | `0x4bc80000` | `0x4bc80000` |
| `header_size` | 1660 | 1660 |

Lo unico distinto son los tamanos: kernel, ramdisk, dtb e imagen entera.

Esto se llama "cabecera igual a la de fabrica".

### Resultado: tampoco arranca

Se flasheo la v3 y paso lo mismo:

```
[6918] [PROFILE] ::: lvl(1) load boot image takes 5022 ms
[6918] panic (caller 0x4c4233a5): ASSERT at
       (platform/common/boot/boot_info.c:554): g_boot_info.hdr_loaded
```

Asi que **la cabecera no era la causa**. Con la cabecera igual a la de
fabrica, sigue fallando.

### Una pista que NO vale

En el `lk` aparece `[avb] ret = 2` y un error de `vbmeta` ("Magic is
incorrect") antes de cargar. Pero eso sale **tambien en los arranques
buenos** de fabrica. La verificacion esta rota siempre; no es la diferencia.

### Lo que sabemos seguro

- Cualquier imagen nuestra coge el camino `load boot image takes` y panic.
- Los arranques buenos de fabrica no escriben esa linea nunca.
- `pstore` siempre vacio: el `lk` usa esa RAM como consola y la borra.

### Lo que aun no sabemos

El `lk` hace `load boot image takes 5021 ms` y despues
`ASSERT ... boot_info.c:554: g_boot_info.hdr_loaded`. Pasa con cualquier
imagen nuestra. Los arranques buenos de fabrica no escriben esa linea.
Falta saber por que el `lk` coge ese camino con nuestra imagen.

## Aislar la causa: cuatro imagenes (15-dic, 00:10)

Se parte de la `boot` de fabrica y se cambia **una sola pieza** en cada
imagen. La cabecera es la de fabrica en las cuatro (mismas direcciones,
mismo `bootopt`, 1660 bytes).

| imagen | kernel | ramdisk | dtb | total |
|---|---|---|---|---|
| `0-control-reempaquetado` | fabrica | fabrica | fabrica | 12.883.968 |
| `1-kernel-nuestro` | **nuestro** | fabrica | fabrica | 17.031.168 |
| `2-ramdisk-nuestro` | fabrica | **nuestro** | fabrica | 13.199.360 |
| `3-dtb-nuestro` | fabrica | fabrica | **nuestro** | 12.828.672 |

Estan en `backups/realme Pad RMP2103/build-2026-12-14-config/aislar/`,
con sus `sha256.txt` y las piezas sueltas en `.bin`.

## Prueba del control: ARRANCA (15-dic, 00:40)

Se flasheo `0-control-reempaquetado.img` (12.582 KB enviados, `OKAY`).
**La tablet arranco**: a los 45 s `adb devices` ya la veia con Android.

Eso deja dos cosas claras:

1. `tools/mkbootimg.py` no rompe nada. Monta una `boot` que este `lk`
   acepta y arranca.
2. La culpa esta en una de las tres piezas que cambiamos: kernel, ramdisk
   o `dtb`. Ya no en el montaje.

### El `expdb` de este arranque (15-dic, 01:20)

Se leyo con `tools/leer-expdb.sh` en cuanto la tablet aparecio otra vez en
USB, con root. Volcado nuevo en
`backups/realme Pad RMP2103/datos/2026-12-15-control/`:

| Dato | Valor |
|---|---|
| Tamano | 20.971.520 B (0x1400000) |
| sha256 | `b0ba61e6…` |
| Arranques en el buffer | 19 |
| Con nuestro `panic` | 6 |
| Ultimo arranque | el de Magisk, cortado por el buffer |

Lo que dice:

- Los 6 `panic` son de las pruebas v1, v2 y v3. **No hay ningun `panic`
  nuevo despues del control**, asi que el arranque del control fue limpio:
  el `lk` cargo esa `boot` y paso al kernel.
- El buffer es circular y guarda 19 arranques. El ultimo (Magisk) queda
  cortado a media escritura, y su parte final ya no esta.
- La sesion del control esta entre las que no panican, pero el buffer ya
  reescribio su final: no se puede ver su ultima linea. Lo que si se ve es
  que no hay fallo.

No hace falta repetir el control.

## Imagen 4: `dtb` nuestro con cabecera MTK (15-dic, 00:55)

| Dato | Valor |
|---|---|
| Nombre | `4-dtb-nuestro-con-cabecera.img` |
| Tamano | 12.828.672 B |
| `dtb` dentro | 54.213 B (FDT nuestro, con la cabecera MTK delante) |
| Cabecera MTK | magic `d7b7ab1e`, 64 B, copiada de la de fabrica |
| sha256 | `bec308f3…` |

La de fabrica lleva el `dtb` con una cabecera MTK de 64 bytes delante. La
imagen 3 mete el `dtb` pelado (`d00dfeed`). La imagen 4 mete el mismo `dtb`
nuestro **dentro de esa cabecera**, con los tamanos parcheados
(`w(4)=64+len(fdt)`, `w(32)=len(fdt)`); el resto de campos, iguales.

### Orden de prueba (reordenado el 15-dic)

Se empieza por el `dtb` con cabecera, porque el control ya arranca y esa es
la diferencia de forma mas grande que queda.

1. **`4-dtb-nuestro-con-cabecera`**. Nuestro `dtb` con la cabecera MTK de
   fabrica. Es la prueba que mas informa.
2. **`3-dtb-nuestro`**. El mismo `dtb`, pero pelado. Solo sirve para saber
   si la cabecera MTK hace falta.
3. **`1-kernel-nuestro`**. Kernel distinto, pero comprimido igual que el de
   fabrica (los dos empiezan por `1f8b`).
4. **`2-ramdisk-nuestro`**. Un initramfs distinto es lo menos probable que
   tumbe al `lk`.

Cada prueba: `fastboot flash boot`, arrancar, esperar 60 s, `expdb` con
`tools/leer-expdb.sh`, y `boot` de fabrica otra vez.

La `0-control-reempaquetado` ya esta hecha y arranca. No se repite.

## Imagen 4 flasheada: FALLA igual (15-dic, 02:05)

| Dato | Valor |
|---|---|
| Imagen | `4-dtb-nuestro-con-cabecera.img` |
| sha256 | `bec308f3…` (comprobado antes de escribir) |
| Envio | 12.528 KB, `OKAY`; escritura `OKAY` |
| Resultado | **no arranca**; la tablet cae al BROM |

Log de este arranque, leido por BROM con `mtkclient` (la tablet ya no daba
`adb`), en `backups/realme Pad RMP2103/datos/2026-12-15-dtb-cabecera/`:

```
[1939] ... (carga de la particion boot)
[6940] [PROFILE] ::: lvl(1) load boot image takes 5022 ms
[6940] panic (caller 0x4c4233a5): ASSERT at (platform/common/boot/boot_info.c:554): g_boot_info.hdr_loaded
```

Es el **mismo fallo** que v1, v2, v3 y que la imagen 3. Antes del `panic` el
`lk` hace lo mismo que siempre: `avb ret = 2`, `boot state: orange`, cuatro
pintados de pantalla y 5 s de carga.

Conclusion: **la cabecera MTK de 64 bytes delante del `dtb` no era la causa.**
Quedan dos piezas por probar: el kernel (`1-kernel-nuestro`) y el ramdisk
(`2-ramdisk-nuestro`). La proxima es el kernel.

La `boot` de fabrica se volvio a escribir por BROM con `mtkclient`
(`w boot`, sector 1512448, 65536 sectores): `Wrote … boot.img`. La tablet
necesita apagar y encender para salir del modo BROM/DA y arrancar Android.

## Probar sin sujetar botones: `tools/probar-arranque.sh`

Sujetar Vol+ y Vol- con el dedo cansa y casi nunca hace falta. Cuando una
`boot` no arranca, esta tablet **cae sola al BROM** unos segundos. El script
espera esa ventana en bucle, asi que el cable puede quedarse puesto.

```sh
cd devices/realme-rmp2103
./tools/probar-arranque.sh "../../../backups/realme Pad RMP2103/build-2026-12-14-config/aislar/1-kernel-nuestro.img"
```

Hace todo esto, en orden:

1. Comprueba la imagen y su suma.
2. Reinicia a fastboot y escribe la `boot`.
3. Espera 90 s a `adb`. Si aparece, arranco: lee el `expdb` por adb.
4. Si no aparece, prueba la lectura del `expdb` por BROM 8 veces.
5. Vuelve a escribir la `boot` de fabrica por BROM.
6. Dice que apagues (12 s el boton) y enciendas.

Sale con 0 si arranco, 2 si no arranco y la de fabrica quedo escrita, 3 si
no pudo leer ni escribir por BROM.

### Arreglo del script (15-dic, 02:45)

Dos fallos, los dos corregidos:

1. `mtk.py script` no aceptaba `--auth` ni `--preloader`, asi que la sesion
   de BROM no arrancaba. Parche local en `tools/mtkclient/mtk.py`: los
   subcomandos `script` y `multi` ahora usan el mismo grupo de opciones que
   `r` y `w`.
2. `probar-arranque.sh` gastaba una ventana de BROM para leer y otra para
   escribir. Ahora hace las dos cosas en **una sola sesion**, con el
   subcomando `script`: `r expdb`, `w boot` y `reset`.

Con eso, una prueba completa necesita **un solo toque** al boton de
encendido: no hay que sujetar Vol+ ni Vol-.

## Imagen 1 (`1-kernel-nuestro`): FALLA (15-dic, 03:00)

| Dato | Valor |
|---|---|
| Imagen | `1-kernel-nuestro.img`, 17.031.168 B, sha `b902675e…` |
| Escritura | `fastboot flash boot`, 16.632 KB, `OKAY` |
| Resultado | **no arranca**; no aparece `adb` |

El vigilante de BROM cogio la ventana y, en **una sola sesion**, hizo las tres
cosas: `r expdb`, `w boot` de fabrica (`Wrote … boot.img`, sector 1512448) y
`reset`. Funciona: no hizo falta sujetar ningun boton.

**Fallo mio:** el script del vigilante borraba `expdb.bin` al empezar y volvio
a entrar, asi que el volcado de este arranque se perdio. Para recuperarlo hay
que tener root otra vez o esperar otra ventana de BROM.

Lo que ya se sabe sin ese volcado: el kernel de fabrica con nuestro kernel
tampoco arranca, igual que las imagenes 1 a 4. Queda el ramdisk
(`2-ramdisk-nuestro`) como unica pieza sin probar.

## Lo que ensena la comunidad (XDA, revisado el 15-dic)

Dos hilos del foro y sus repositorios dan datos utiles:

| Fuente | Que aporta |
|---|---|
| `Realme-Pad-Dev/android_device_realme_RMP6768` (BoardConfig) | Los valores exactos para montar la `boot`: base `0x40078000`, offset del kernel `0x8000`, ramdisk `0x07c08000`, tags y dtb `0x0bc08000`, `second` `0x00e88000`, pagina 2048, cabecera v2, kernel `Image.gz` y dtb dentro de la imagen |
| `neilchetty/releases` etiqueta `12082022` | `twrp.img` y `vbmeta.img`, hechos para esta tablet |
| Instrucciones de flashing del proyecto (`telegra.ph`) | El orden que les funciona: `fastboot --disable-verification flash vbmeta vbmeta.img`, `fastboot flash recovery twrp.img`, `fastboot reboot recovery`, y la ROM por `adb sideload` |
| `Realme-Pad-Dev/android_kernel_realme_RMP6768` | Kernel 4.14 del fabricante con sus parches, `RMP6768_defconfig` |

### Comparacion de cabeceras (medida hoy)

| Imagen | kernel | ramdisk | dtb | dtb_addr | total |
|---|---|---|---|---|---|
| fabrica `boot` | 12.068.575 | 702.294 | 110.575 | `0x4bc80000` | 33.554.432 |
| fabrica `recovery` | 12.068.294 | 7.592.282 | 110.575 | `0x4bc80000` | 33.554.432 |
| TWRP de la comunidad | 12.347.105 | 20.859.799 | 110.575 | **`0x41f78000`** | 33.554.432 |
| nuestra 4 | 12.068.575 | 702.294 | **54.213** | `0x4bc80000` | 12.828.672 |

Dos cosas quedan claras:

1. Nuestra cabecera es igual a la de fabrica en todos los campos, incluidos
   `second_size` y `second_addr`, que son 0 en las dos. La cabecera no es el
   problema.
2. El TWRP de la comunidad arranca en esta tablet con `dtb_addr` distinto
   (`0x41f78000`), 20 MB de ramdisk y una imagen de 32 MB. O sea: este `lk`
   **si** arranca imagenes que no son de fabrica, pero siempre con el `dtb`
   de fabrica y el kernel de 4.14.

### Lo que esto sugiere

Todas las imagenes que arrancan en esta tablet llevan **el `dtb` de fabrica**
(110.575 B) y un kernel 4.14. Las nuestras llevan un `dtb` de mainline
(54.213 B) o un kernel 6.x. El fallo sale con las dos cosas por separado
(imagen 1 y imagenes 3 y 4), asi que no es una pieza suelta: el `lk` no acepta
ni nuestro kernel ni nuestro `dtb`, y no dice por que.

### Copias hechas hoy, por si acaso

Con root se guardaron las particiones tal como estan:
`particiones/copiados-2026-12-15/` (`boot-magisk-actual.img` 33.554.432 B,
`recovery-de-momento.img` 33.554.432 B). Ademas el firmware A.05 ya tenia
`recovery.img`, asi que la vuelta atras de la particion `recovery` tambien
esta cubierta.

### Siguiente prueba propuesta

Probar la imagen nuestra en la particion **`recovery`**, como hace el TWRP:

```
fastboot --disable-verification flash vbmeta vbmeta.img
fastboot flash recovery boot-rmp2103-pmos-v3.img
fastboot reboot recovery
```

Ventaja: la `boot` de fabrica se queda escrita, asi que Android sigue
arrancando aunque falle. Vuelta atras: `fastboot flash recovery recovery.img`
del firmware A.05.

## El vigilante del BROM, arreglado (15-dic, 09:10)

Antes vivia en `%TEMP%igilar-brom.sh` y borraba `expdb.bin` al empezar: por
eso se perdio el volcado del intento 1. Ahora esta en `tools/vigilar-brom.sh`
y cumple cuatro reglas:

- **No borra nada.** Cada lectura busca un nombre libre: `expdb.bin`,
  `expdb-2.bin`, `expdb-3.bin`...
- **Sale en cuanto escribe.** En cuanto ve `Wrote` en el registro de
  `mtkclient` termina; no espera a que acabe la sesion.
- **Sirve para cualquier particion.** Uso:
  `./tools/vigilar-brom.sh <carpeta-datos> [particion] [imagen]`
  (por defecto `boot` y el `boot.img` de fabrica). Asi vale tambien para
  devolver la `recovery` de fabrica.
- **No toca botones.** Espera al BROM con un solo PowerShell que mira el USB
  cada 300 ms.

Copia `auth_sv5.auth`, el preloader y la imagen a
`%TEMP%rom-vigia`, porque `mtk.py` no admite espacios en las rutas y el
Escritorio los tiene.

`tools/probar-arranque.sh` ya lo llama, asi que la logica esta en un solo
sitio. Los dos pasan `sh -n`.

## Prueba en `recovery`: FALLA (15-dic, 09:40)

Se escribio `boot-rmp2103-pmos-v3.img` (17.291.264 B, sha `48df0c8b...`) en
la particion `recovery` (mmcblk0p1, 33.554.432 B) y se pidio
`adb reboot recovery`. No se escribio `vbmeta`: no hizo falta.

| Paso | Resultado |
|---|---|
| `fastboot flash recovery ...v3.img` | `Writing 'recovery' OKAY [0.237s]` |
| `adb reboot recovery` | sin adb en 120 s |
| Pantalla y USB | negro, el USB desaparecio, no hubo BROM |
| Despues | Android solo, a los ~33 s |

`expdb` leido por adb con root: `datos/2026-12-15-recovery/expdb.bin`
(20.971.520 B). El intento esta en `lk.txt`, lineas 22193-22641:

```
[1126] MT65XX_RECOVERY_KEY 0x11
[1913] avb_vbmeta_image.c:65: ERROR: Magic is incorrect.
[1913] avb_slot_verify.c:764: ERROR: boot: invalid vbmeta header
[1935] [avb] boot/recovery vfy time = 11 ms
[1935] [avb] avb_ret = 0
[1936] [avb] ret = 2
[1936] boot state: orange
[6945] [PROFILE] ::: lvl(1) load boot image takes 5021 ms
[6945] panic: ASSERT at (platform/common/boot/boot_info.c:554): g_boot_info.hdr_loaded
```

Es el mismo fallo que en `boot`, con los mismos 5021 ms exactos. Cambiar de
particion no cambia nada. `MT65XX_RECOVERY_KEY` demuestra que `lk` si miro la
`recovery`.

### Lo que este registro NO tiene

- No llego a leer el cuerpo de la imagen: no hay `mmc read 65536 blks` ni
  `ufdt_apply_overlay`. Paro antes, en la vbmeta.
- No se escribio `vbmeta`. La copia de ahora esta en
  `particiones/copiados-2026-12-15/vbmeta-actual.img` (8 MiB, sha
  `e6457759...`).

### Un registro viejo que si llega mas lejos

En el mismo volcado, `lk.txt` lineas 16900-16970 (de cuando se probo el TWRP)
el cargador pasa de la vbmeta:

```
avb_slot_verify.c:447: ERROR: boot: Hash of data does not match digest in descriptor.
mblock_reserve-R 0x40080000 kernel / 0x47c80000 ramdisk / 0x4bc80000 dtb
ERROR: ufdt_overlay_do_fixups(): No node __symbols__ in main dtb.
ERROR: ufdt_overlay_apply(): failed to perform fixups in overlay
ufdt_apply_overlay() failed! boot image dtb_overlay fail
[avb] boot/recovery vfy time = 623 ms
[avb] ret = -1
```

Ahi si leyo 32 MB y monto los bloques. Fallo al aplicar el overlay del `dtb`
de la imagen. Con una vbmeta legible, el problema deja de ser la cabecera y
pasa a ser el `dtb` de dentro de la imagen.

### Estado de la tablet

`recovery` de fabrica reescrita (`Writing 'recovery' OKAY`) y comprobada:
Android arranca con root, adb a los 115 s.

## `vbmeta` de la comunidad + nuestra imagen en `recovery` (15-dic, 09:55)

Se escribio la `vbmeta` de la comunidad (4.096 B, sha `f6da5489...`,
copiada en `particiones/vbmeta-comunidad.img`) con
`fastboot --disable-verification flash vbmeta`, y nuestra imagen otra vez en
`recovery`. Despues, `adb reboot recovery`.

| Paso | Resultado |
|---|---|
| `vbmeta` | OK. Ahora tiene firma `AVB0` (antes daba `Magic is incorrect`) |
| `fastboot flash recovery ...v3.img` | `Writing 'recovery' OKAY [0.248s]` |
| `adb reboot recovery` | la tablet arranco **Android**, no la `recovery` |
| adb | volvio a los 129 s, con root por Magisk |

### Lo que dice el `expdb`

`datos/2026-12-16-recovery-vbmeta/expdb-2.bin` (20.971.520 B), 5 arranques.
En ninguno sale `MT65XX_RECOVERY_KEY` ni un solo `panic`:

```
[2059] [PROFILE] mmc read 65536 blks in 403 ms
[2339] [avb] boot/recovery vfy time = 687 ms
[2339] [avb] avb_ret = 0
[2339] [avb] ret = 0
[2340] boot state: orange
```

La `vbmeta` de la comunidad arregla lo de la firma: ya no hay
`Magic is incorrect` y `lk` lee los 32 MB. Pero **no hubo prueba de la
`recovery`**: el cargador no recibio la orden.

### Por que no la recibio

- `misc` (mmcblk0p2) empieza por `bootonce-bootloader`, no por
  `boot-recovery`. `adb reboot recovery` no dejo marca.
- `boot_para` (mmcblk0p24) esta todo a cero. `lk` lo mira y dice
  `boot_para magic error` (sale en todos los arranques).
- En esta tablet la `recovery` solo se abre desde el menu de `lk`, con los dos
  botones de volumen. Ya estaba escrito en `plan-port.md`.

Conclusion: para probar nuestra imagen en `recovery` hay que entrar por el
menu, no por orden. La imagen y la `vbmeta` ya estan puestas.

## Salto grande: en `recovery` el cargador SI carga nuestra imagen (15-dic, 10:30)

Con la `vbmeta` de la comunidad, nuestra imagen escrita con `dd` en
`recovery` y la entrada por el menu de `lk` (los dos volumenes), el cargador
llega mucho mas lejos que nunca.

Lo primero, dos cosas aprendidas:

- **`fastboot flash recovery` no escribe en esta tablet.** Contesta
  `Writing 'recovery' OKAY`, pero al leer la particion el kernel sigue siendo
  el de fabrica (12.068.294 B). Con `dd` y root si escribe: 16.214.911 B
  comprobados leyendo de vuelta.
- **Despues de cada reinicio hay que quitar y poner el cable USB.** Si no, el
  PC no ve la tablet.

`expdb`: `datos/2026-12-16-recovery-vbmeta/expdb-6.bin`, registro en
`v6/lk.txt`, lineas 15264-15973.

```
[905] MT65XX_RECOVERY_KEY 0x11
ERROR: ufdt_overlay_do_fixups(): No node __symbols__ in main dtb.
ERROR: ufdt_overlay_apply(): failed to perform fixups in overlay
[7238] ufdt_apply_overlay() failed!
[7238] boot image dtb_overlay fail
[7240] [avb] boot/recovery vfy time = 679 ms
[7240] [avb] ret = 0
[7240] boot state: orange
[12250] [PROFILE] ::: lvl(1) load recovery image takes 5689 ms
[12256] kernel real kernel_sz=0x00f76b7f      <- 16.214.911, nuestro kernel
[12265] Met bootstrap2.
[12772] [PROFILE] ::: lvl(1) decompress_kernel takes 516 ms
[12775] PASS memory DTS node
[12777] [atf] ATF does not support ram dump
[12777] panic (caller 0x4c423313): ASSERT at (app/mt_boot/mt_boot.c:1166): 0
```

### Que significa

Antes el cargador no pasaba de la cabecera (`g_boot_info.hdr_loaded` a los
5021 ms). Ahora:

1. Lee la imagen entera de `recovery` (5689 ms).
2. Descomprime **nuestro** kernel (516 ms).
3. Monta la memoria (`PASS memory DTS node`).
4. Muere en una comprobacion de `mt_boot.c`, linea 1166.

Y deja dos pistas claras:

- **`ufdt_apply_overlay()` falla.** Nuestro `dtb` no tiene el nodo
  `__symbols__`, asi que el `dtb` de `lk` no puede aplicar el `dtbo` de la
  tablet. El error no es fatal, pero dice que el arbol que ve el kernel no
  esta completo.
- **El `panic` llega justo despues de preparar el arbol de memoria y del
  aviso `[atf] ATF does not support ram dump`.** Es el ultimo paso antes de
  saltar al kernel.

### Estado de la tablet

`recovery` de fabrica reescrita con `dd` y comprobada (kernel 12.068.294 B).
Android arranca con root. La `vbmeta` de la comunidad se queda puesta.

### Siguiente experimento

Una sola cosa: una imagen con **nuestro kernel y el `dtb` de fabrica**
(110.575 B). Si el `panic` de `mt_boot.c:1166` desaparece, el culpable es el
`dtb`; si sigue, es otra cosa y se prueba el ramdisk.

### Resultado de la E11 (15-dic)

Imagen: `boot-rmp2103-e11-dtb-fabrica.img` (kernel nuestro 16.214.911 B +
`dtb` de fabrica 110.511 B, misma cabecera que v3). Escrita en `boot` con
`dd` y comprobada.

En el `expdb` (leido por adb, sin Magisk hasta re-flashear) aparecen tres
arranques con `kernel real kernel_sz=0x00f76b7f` y:

- **0 lineas de `panic`.**
- **0 `ufdt_apply_overlay() failed`.**
- **0 referencias a `mt_boot.c`.**

El `panic` de `mt_boot.c:1166` desaparece al usar el `dtb` de fabrica. El
culpable era el `dtb`: nuestro `dtb` no tenia `__symbols__` ni los nodos
que `lk` necesita antes de saltar al kernel. La tablet se quedo en el logo
de Realme (el kernel arranco pero no hay Android para el, como es esperable
con un kernel mainline).

### Estado de la tablet

`boot` re-flasheado con Magisk v31.1 (root activo). `recovery` de fabrica.
`vbmeta` de la comunidad. Android arranca con root.
