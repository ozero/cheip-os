#!/usr/bin/env python3
"""Genera mt6768-realme-rmp2103-lk-compat.dtsi a partir del dtbo de la tablet.

El cargador (lk) aplica SIEMPRE el overlay de la particion dtbo sobre el DTB
que va dentro de la imagen de arranque. libufdt busca en /__symbols__ del DTB
base cada etiqueta que usa el overlay (__fixups__); si falta una, el overlay
no se aplica y lk se queda colgado/panica.

Este script lee los nombres de __fixups__ del dtbo y escribe un dtsi con:
  - un nodo inerte por etiqueta bajo /mtk-lk-sink (sin compatible: el kernel
    no crea dispositivo);
  - /chosen, /odm y /gpio@10005000 con etiqueta, porque lk los busca por ruta;
  - un nodo /__symbols__ que resuelve las 44 etiquetas del overlay;
  - el nodo con compatible "mediatek,scp" (platform_fdt_scp lo exige).

Uso: ./tools/gen-lk-compat-dtsi.py > mt6768-realme-rmp2103-lk-compat.dtsi
     ./tools/gen-lk-compat-dtsi.py ruta/dtbo.img > ...
"""
import os
import re
import struct
import subprocess
import sys
import tempfile

AQUI = os.path.dirname(os.path.abspath(__file__))
DEFECTO = os.path.join(AQUI, "..", "..", "..", "..",
                       "backups", "realme Pad RMP2103", "particiones",
                       "firmware-A.05", "dtbo.img")
MAGIA_DTBO = 0xD7B7AB1E


def sacar_overlay(dtbo_img):
    """Devuelve el primer DTB del dtbo.img que tenga /__fixups__."""
    datos = open(dtbo_img, "rb").read()
    magia, total, cabecera, tam_entrada, entradas, off_tabla, pag = \
        struct.unpack(">IIIIIII", datos[:28])
    if magia != MAGIA_DTBO:
        raise SystemExit("no es un dtbo.img (magia %#x)" % magia)
    for i in range(entradas):
        off = off_tabla + i * tam_entrada
        tam, desp, ident, _ = struct.unpack(">IIII", datos[off:off + 16])
        dtb = datos[desp:desp + tam]
        if dtb[:4] != b"\xd0\x0d\xfe\xed":
            continue
        with tempfile.NamedTemporaryFile(suffix=".dtb", delete=False) as f:
            f.write(dtb)
            nombre = f.name
        try:
            r = subprocess.run(["fdtget", "-p", nombre, "/__fixups__"],
                               capture_output=True, text=True)
            if r.returncode == 0 and r.stdout.strip():
                return nombre, r.stdout.split()
        finally:
            os.unlink(nombre)
    raise SystemExit("el dtbo no tiene __fixups__")


def main():
    origen = sys.argv[1] if len(sys.argv) > 1 else DEFECTO
    dtb, etiquetas = sacar_overlay(origen)

    # lk busca estas tres por ruta (no solo por simbolo).
    especial = {
        "chosen": "/chosen",
        "odm": "/odm",
        "gpio": "/gpio@10005000",
    }

    lineas = []
    lineas.append("/* GENERADO por tools/gen-lk-compat-dtsi.py: no editar a mano.")
    lineas.append(" * Etiquetas del overlay dtbo que lk exige en /__symbols__: %d." %
                  len(etiquetas))
    lineas.append(" */")
    lineas.append("")
    lineas.append("/ {")
    lineas.append("\treserved-memory {")
    lineas.append("\t\t#address-cells = <2>;")
    lineas.append("\t\t#size-cells = <2>;")
    lineas.append("\t};")
    lineas.append("")
    lineas.append("\t/* lk lee los LEDs y el brillo de /odm */")
    lineas.append("\tlk_odm: odm { };")
    lineas.append("")
    lineas.append("\t/* lk lee gpio_init_default de /gpio@10005000 */")
    lineas.append("\tlk_gpio: gpio@10005000 {")
    lineas.append("\t\treg = <0 0x10005000 0 0x1000>;")
    lineas.append("\t};")
    lineas.append("")
    lineas.append("\tmtk-lk-sink {")

    anclas = []
    hijos = []
    syms = []
    for et in etiquetas:
        if et in especial:
            syms.append((et, especial[et]))
            anclas.append("lk_" + et)
            continue
        cuerpo = []
        if et == "scp":
            cuerpo.append('\t\t\tcompatible = "mediatek,scp";')
            cuerpo.append('\t\t\tstatus = "disabled";')
        m = re.fullmatch(r"i2c(\d+)", et)
        if m:
            cuerpo.append("\t\t\tid = <%s>;" % m.group(1))
        nombre = et.replace("_", "-")
        etiqueta = "lk_" + et
        anclas.append(etiqueta)
        syms.append((et, "/mtk-lk-sink/" + nombre))
        if cuerpo:
            hijos.append("\t\t%s: %s {" % (etiqueta, nombre))
            hijos.extend(cuerpo)
            hijos.append("\t\t};")
        else:
            hijos.append("\t\t%s: %s { };" % (etiqueta, nombre))

    lineas.append("\t\t/* fuerza a dtc a dar phandle a cada nodo destino */")
    lineas.append("\t\tlk-phandle-anchors = <" +
                  "\n\t\t\t".join("&" + a for a in anclas) + ">;")
    lineas.extend(hijos)
    lineas.append("\t};")
    lineas.append("")
    lineas.append("\t/* lk exige por compatible un nodo \"mediatek,scp\" (platform_fdt_scp);")
    lineas.append("\t * mainline no tiene driver para el. status disabled: lk no carga el")
    lineas.append("\t * firmware del SCP. */")
    lineas.append("\tscp@10500000 {")
    lineas.append("\t\tcompatible = \"mediatek,scp\";")
    lineas.append("\t\tstatus = \"disabled\";")
    lineas.append("\t\tscp_sramSize = <0x80000>;")
    lineas.append("\t\treg = <0 0x10500000 0 0x80000>;")
    lineas.append("\t};")
    lineas.append("")
    lineas.append("\t__symbols__ {")
    for nombre, ruta in syms:
        lineas.append('\t\t%s = "%s";' % (nombre, ruta))
    lineas.append("\t};")
    lineas.append("};")
    print("\n".join(lineas))


if __name__ == "__main__":
    main()
