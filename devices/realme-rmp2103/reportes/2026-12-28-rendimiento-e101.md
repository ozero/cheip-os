# E101 - cpufreq con proc-supply

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e101/logs/
- Montaje: boot work-e101/boot-rmp2103-e101.img (sha256
  4c4d310f43883f314231e47c9dbc42af4ef48e639dbd9f056af49586f8028930) +
  cache work-e101/cache-e101.img (sha256
  5c245627b390ec412fbf00a3a1dba70200b061d2e42770f4bf2407383a2a99b1).
- Cambio funcional: anadir proc-supply a cci y cpu0..cpu7 en el DTS y el
  patch 0007 (cluster0 A55 con mt6358_vproc12_reg, cluster1 A75 con
  mt6358_vproc11_reg), igual que mt6768-xiaomi-merlin.dts.

## Resultado
- mediatek-cpufreq crea los dos dominios: policy0 (500 MHz..1.8 GHz) y
  policy6 (850 MHz..2.0 GHz). Governor schedutil moviendo frecuencias.
- time_in_state a 60 s: la mayoria del tiempo en 500 MHz y 850 MHz, con
  subidas a 1.8 GHz bajo carga. El ahorro de energia ya funciona.

## Siguiente
- E102: GPU Panfrost para salir del render por software.
