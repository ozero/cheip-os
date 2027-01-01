# E103 - libLLVM.so.23.1 y render GPU

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e103/logs/
- Montaje: boot E102 + cache work-e103/cache-e103.img (sha256
  95df4d6515da50b2af6466da9870a715c90713d79131a4676ea16eabd05a540e).
- Cambio funcional: anadir libLLVM.so.23.1 a /usr/lib para que Mesa cargue
  el driver Panfrost y femtovg pueda usar la GPU.

## Resultado
- cheip-shell: "Using FemtoVG OpenGL renderer", "backend linuxkms-femtovg,
  renderer GPU".
- Usuario: "muy fluida! genial".
- Queda aviso de libinput "event processing lagging behind by 29ms" y la GPU
  aun oscila con simple_ondemand.
