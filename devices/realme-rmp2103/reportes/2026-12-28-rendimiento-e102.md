# E102 - GPU Mali-G52 con Panfrost

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e102/logs/
- Montaje: boot work-e102/boot-rmp2103-e102.img (sha256
  b777a7c0b7df5d7865f420f0e4db51ed0ea4eac310b4d91f50121b02933370ef, se
  reutiliza en E103..E107) + cache work-e102/cache-e102.img (sha256
  f961d3781a3b1b5113bc121343358dadd6c136a3d99ffd611ff77063c1b72bb7).
- Cambio funcional: nodo &gpu { mali-supply = <&mt6358_vgpu_reg>;
  status = "okay"; } en DTS y patch 0007.

## Resultado
- Panfrost registra card0/card1 y renderD128 en /dev/dri.
- El shell arranca con SLINT_BACKEND=linuxkms-femtovg, pero Mesa falla al
  abrir dri: falta libLLVM.so.23.1 (lo necesita libgallium-26.3.1.so). El
  shell sale con rc=1 y el respawn lo reintenta.

## Siguiente
- E103: meter libLLVM.so.23.1 en el rootfs.
