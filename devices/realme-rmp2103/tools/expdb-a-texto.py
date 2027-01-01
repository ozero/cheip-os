#!/usr/bin/env python3
"""Comprueba un volcado de la particion expdb y separa sus bloques en texto.

Uso:  python expdb-a-texto.py <expdb.bin> <carpeta-salida>

Escribe en la carpeta:
  expdb.txt       todas las cadenas, en orden
  preloader.txt   solo el bloque del PreLoader de cada arranque
  lk.txt          solo el bloque de lk de cada arranque
  resumen.txt     tamanos, cabecera, sesiones y marcas

Sale con 0 si el volcado parece expdb, 2 si no lo parece.

Formato real, comprobado en la tablet el 14-dic-2026: la particion son 20 MB y
el registro vive en los ultimos 2 MB, que es el buffer de MediaTek
(EMMC_LOG_BUF_SIZE = 0x200000). Es circular y guarda muchos arranques. En cada
arranque el PreLoader escribe su texto, luego `welcome to lk`, y luego el texto
de lk. La marca de que empieza un arranque nuevo es `[PMIC]Preloader Start`.
"""
import os
import sys

TAM_EXPDB = 0x1400000   # 20 MB: la particion de esta tablet
TAM_BUFFER = 0x200000   # 2 MB: donde vive el registro, al final

MARCA_PL = b"Preloader Start"
MARCA_LK = b"welcome to lk"

SENALES = [
    MARCA_PL, b"preloader", b"PreLoader", MARCA_LK, b"LK_VER_TAG",
    b"PMIC", b"DRAM", b"eMMC",
]

# Si aparecen en su sitio, el volcado es de otra particion.
# (marca, desplazamiento, motivo)
FALSOS = [
    (b"ANDROID!", 0, "es una imagen de arranque (boot/recovery), no expdb"),
    (b"EFI PART", 0, "es una tabla de particiones, no expdb"),
    (bytes([0x53, 0xEF]), 0x438, "es un sistema de ficheros ext, no expdb"),
]


def cadenas(datos, minimo=4):
    """Una linea por cada tramo de texto imprimible.

    CR, LF y los bytes nulos cortan: asi cada linea del registro sale entera.
    """
    trozo = bytearray()
    for b in datos:
        if 32 <= b < 127:
            trozo.append(b)
        else:
            if len(trozo) >= minimo:
                yield trozo.decode("ascii", "replace")
            trozo = bytearray()
    if len(trozo) >= minimo:
        yield trozo.decode("ascii", "replace")


def lineas(datos, minimo=4):
    return list(cadenas(datos, minimo))


def todas(datos, marca):
    pos = []
    i = datos.find(marca)
    while i >= 0:
        pos.append(i)
        i = datos.find(marca, i + 1)
    return pos


def main():
    if len(sys.argv) != 3:
        print(__doc__)
        return 1
    origen, salida = sys.argv[1], sys.argv[2]
    datos = open(origen, "rb").read()
    os.makedirs(salida, exist_ok=True)

    print("== comprobacion")
    print("  tamano: %d bytes (0x%x)" % (len(datos), len(datos)))
    print("  primeros 16 bytes: %s" % " ".join("%02x" % b for b in datos[:16]))

    problemas = []
    if len(datos) != TAM_EXPDB:
        problemas.append("tamano 0x%x; la particion expdb es 0x%x" % (len(datos), TAM_EXPDB))
    if not datos.strip(b"\x00"):
        problemas.append("todo el volcado son ceros")
    if datos.count(b"\xff") == len(datos):
        problemas.append("todo el volcado son 0xff")
    for marca, sitio, motivo in FALSOS:
        if datos[sitio:sitio + len(marca)] == marca:
            problemas.append(motivo)

    encontradas = [(s, datos.count(s)) for s in SENALES if datos.count(s)]
    encontradas.sort(key=lambda x: -x[1])
    if not encontradas:
        problemas.append("no hay ninguna marca de registro de arranque")

    print("  marcas:")
    for s, n in encontradas[:8]:
        print("    %-18s %d" % (s.decode(errors="replace"), n))

    if problemas:
        print("== NO PARECE EXPDB")
        for p in problemas:
            print("  - %s" % p)
        return 2
    print("  ok: parece expdb")

    # Zona con datos.
    inicio = 0
    while inicio < len(datos) and datos[inicio] in (0x00, 0xFF):
        inicio += 1
    zona = len(datos) - inicio
    print("== zona con datos")
    print("  empieza en 0x%x y mide %d bytes (0x%x)" % (inicio, zona, zona))
    if zona <= TAM_BUFFER:
        print("  encaja con el buffer de 2 MB al final de la particion")
    else:
        print("  es mas grande que el buffer de 2 MB: puede haber mas de un ciclo")

    # Sesiones: cada `Preloader Start` abre una, cada `welcome to lk` la parte.
    arranques = todas(datos, MARCA_PL)
    lks = todas(datos, MARCA_LK)
    print("== separacion en bloques")
    if not arranques:
        print("  no hay ninguna marca '%s': no puedo separar" % MARCA_PL.decode())
        bloque_pl, bloque_lk = [], []
    else:
        bloque_pl, bloque_lk = [], []
        sesiones = []
        for n, ini in enumerate(arranques):
            fin = arranques[n + 1] if n + 1 < len(arranques) else len(datos)
            lk = next((p for p in lks if ini < p < fin), None)
            if lk is None:
                corte = fin
            else:
                corte = lk
            sesiones.append((n + 1, ini, corte, fin, lk))
            bloque_pl.append(datos[ini:corte])
            if lk is not None:
                bloque_lk.append(datos[lk:fin])

        print("  %d arranques en el buffer" % len(arranques))
        for n, ini, corte, fin, lk in sesiones[-4:]:
            print("    arranque %d: PreLoader 0x%x-0x%x (%d B), lk 0x%x-%d (%s)"
                  % (n, ini, corte, corte - ini,
                     lk if lk else 0, fin,
                     "%d B" % (fin - lk) if lk else "sin marca"))

    def escribir(nombre, trozos):
        ruta = os.path.join(salida, nombre)
        total = 0
        with open(ruta, "w", encoding="utf-8", newline="\n") as f:
            for k, trozo in enumerate(trozos, 1):
                f.write("===== bloque %d de %d =====\n" % (k, len(trozos)))
                for l in lineas(trozo):
                    f.write(l + "\n")
                    total += 1
        return total

    n = escribir("preloader.txt", bloque_pl)
    print("  preloader.txt: %d lineas" % n)
    n = escribir("lk.txt", bloque_lk)
    print("  lk.txt: %d lineas" % n)

    with open(os.path.join(salida, "expdb.txt"), "w", encoding="utf-8", newline="\n") as f:
        for l in lineas(datos):
            f.write(l + "\n")

    with open(os.path.join(salida, "resumen.txt"), "w", encoding="utf-8", newline="\n") as f:
        f.write("origen: %s\n" % origen)
        f.write("tamano: %d bytes (0x%x)\n" % (len(datos), len(datos)))
        f.write("zona con datos: 0x%x, %d bytes\n" % (inicio, zona))
        f.write("arranques: %d\n" % len(arranques))
        f.write("marcas: %s\n" % ", ".join("%s=%d" % (s.decode(errors="replace"), n) for s, n in encontradas))
    return 0


if __name__ == "__main__":
    sys.exit(main())
