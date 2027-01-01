# E86 pantalla: apagado stock 0x28/50ms/0x10/120ms; el reencendido falla (DCS NOP timeout -62)

- Fecha: 2026-12-27
- @vicentolabs. Un solo cambio respecto a E85: en `hx83102_disable`, solo para
  rmp2103 (`stock_sequence`), retardo de 50 ms entre 0x28 y 0x10 y 120 ms tras
  0x10 (y aviso dev_info). Prueba: `fb0/blank` 4 -> 0.

## REA Android (hx83_hdp_dsi_vdo_txd.c, solo lectura de fuente)
- `lcm_suspend` stock: BL_EN=0; si NO hay gesture usa
  `lcm_deep_sleep_mode_in_setting` (0x28, 40 ms, 0x10, 70 ms, 0xB9 3
  {0x83,0x10,0x2E}, 0xB1 {0x11}, 10 ms); con gesture usa
  `lcm_sleep_mode_in_setting` (0x28, 50 ms, 0x10, 120 ms). E86 replica esta
  ultima (la de gesture); el apagado normal de Android sin gesture es la deep.
- `lcm_resume` -> `lcm_init`: reset 1 -> 2 ms -> 0 -> 5 ms -> 1 -> 100 ms;
  tabla `lcm_initialization_setting` completa (termina 0x11, 150 ms, 0x29,
  20 ms); BL_EN=1 y escritura SGM 0x10=0x1f, 0x11=0x25.
- El port hace el mismo reset y cargador, pero tras init envia 0x11, 120 ms y
  0x29, y `hx83102_enable` espera 130 ms (diferencia menor anotada; no tocada).

## Cambio aplicado (~/mt6768, sin commit)
- `panel-himax-hx83102.c`, `hx83102_disable`: si `ctx->desc->stock_sequence`
  -> `0x28`, 50 ms, `0x10`, 120 ms; resto sin cambios (0x28+0x10, 150 ms).
- Image sha f7d33a7fa6546a05582789f0eb72788b870a76ad85375b7d458b20f79a171c31
- DTB sin cambios (7641ab7f...). Boot E86 sha 2ab2bb19d862c9dce9de4fd3421b2c5760c79ecb0825a6756be2a0a03d569efd.
  Cache E86 sha 63b9d585dd078a49c603acb3941c1e5a80a363aac63dd58d02c0466449a2cc5d.

## Resultado (datos/2026-12-27-e86/)
- Arranque: lectura inicial DCS 0x52 OK (actual=3328, blank=4).
- Ciclo 1, blank=4: disable stock ejecutado
  (`disable: secuencia stock 0x28/50ms/0x10/120ms`, 2.077 s); gpios 33, 35,
  45 y 107 a low, 34 hi; DSI poweroff completo sin timeouts.
- Lectura de `actual_brightness` con el panel ya apagado (script E86): dos
  `Wait DSI IRQ(0x00000003) Timeout` (5.35 s y 7.37 s, 2 s cada uno).
- Ciclo 1, blank=0: `hx83102_prepare` enciende reguladores y envia DCS NOP ->
  `Wait DSI IRQ(0x00000002) Timeout` (9.41 s) y
  `sending DCS NOP failed: -62`; rollback: `Wait DSI IRQ(0x00000008) Timeout`
  + `failed to switch cmd mode` (10.085 s) y
  `[drm:drm_panel_enable] failed to enable backlight: -62`; luego
  `vblank wait timed out` (WARNING) y `flip_done timed out` en bucle.
- fbcon intenta unblank por su cuenta (42.7 s, 74.4 s) y el `echo 0` no retorna
  hasta ~140 s; ciclo 2 blank=4 a 140.5 s (`failed to disable backlight: -62`,
  `disable: secuencia stock`, timeouts 0x8, `sending DCS SET_DISPLAY_OFF
  failed: -62`, `Skipping unprepare of already unprepared panel`); el script
  queda bloqueado en el blank=0 del ciclo 2 y no llega a volcar dmesg.log.
  El dmesg se recupero de expdb (pstore_blk): `dmesg-expdb-e86.txt`.
- Usuario: "ahora negra la pantalla entera".
- Android restaurado (`boot_completed=1`); cache leido y expdb extraido.

## Analisis (causa probable, a confirmar en E87)
- `hx83102_bl_get_brightness` manda DCS 0x52 siempre, sin comprobar si el panel
  esta preparado. Las dos lecturas con panel apagado entran en
  `mtk_dsi_host_transfer` con el DSI en poweroff (refcount 0):
  `mtk_dsi_lane_ready()` pone `lanes_ready=true` y toca PHY/DSI apagados; el
  comando expira (timeout 0x3).
- Al reencender, `mtk_dsi_poweron` enciende PHY/clocks, pero
  `mtk_dsi_lane_ready()` ya no hace nada (`lanes_ready=true`): no reprograma
  DSI_TXRX_CTRL, no resetea DPHY ni saca el clock de ULP. El NOP no obtiene
  CMD_DONE.
- El timeout 0x8 posterior es del poweroff del rollback:
  `mtk_dsi_switch_to_cmd_mode` espera VM_DONE con el DSI ya en modo comando.
- No confirmado aun que blank=4 -> 0 funcione sin esas lecturas (E87).

## Conclusion / siguiente
- E86 no valida el retardo stock por el fallo del reencendido; el retardo en si
  no parece la causa (el apagado se completo sin errores).
- E87: mismo kernel, script que NO lee `actual_brightness` con el panel apagado
  (blank=4 -> esperar -> blank=0), lanzando los echo en background y volcando
  dmesg a cache tras cada paso.
- Despues: corregir el driver del panel para no mandar DCS en get/update con el
  panel unprepared (cachear el brillo).