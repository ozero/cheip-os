#!/usr/bin/env python3
"""Restaura la particion boot de Android desde Linux/Alpine por consola serie.

Transfiere boot-magisk-31.1.img comprimido y en base64, lo escribe en
/dev/mmcblk0p39, verifica sha256 y, si se pide, reinicia.
"""
import argparse
import base64
import gzip
import hashlib
import os
import re
import sys
import time

import serial
from serial.tools import list_ports

IMAGEN = ("C:/Users/PC/Desktop/tablets cheip OS/backups/realme Pad RMP2103/"
          "build-2026-12-14-config/boot-magisk-31.1.img")
IMAGEN_SHA = "287d56fd24da301ac98f84ab6d50039a3e4b931cb40a8e5643189800117b9f6a"
IMAGEN_BYTES = 33554432
PART_SECTORES = 65536


def buscar_puerto(preferido):
    if preferido:
        return preferido
    for p in list_ports.comports():
        if (p.vid or 0) == 0x0525 and (p.pid or 0) == 0xa4a7:
            return p.device
    return None


def leer_hasta(ser, patron, timeout):
    buf = bytearray()
    fin = time.time() + timeout
    while time.time() < fin:
        b = ser.read(4096)
        if b:
            buf.extend(b)
            txt = buf.decode("utf-8", "replace")
            if re.search(patron, txt):
                return True, txt
        else:
            time.sleep(0.01)
    return False, buf.decode("utf-8", "replace")


def enviar_b64(ser, b64, etiqueta):
    total = len(b64)
    inicio = time.time()
    ultimo = 0
    paso = 8192
    for i in range(0, total, paso):
        ser.write(b64[i:i + paso])
        hecho = i + paso
        if hecho - ultimo >= 1024 * 1024:
            ultimo = hecho
            dt = max(time.time() - inicio, 0.001)
            print("%s: %.1f/%0.1f MB (%.0f kB/s)" %
                  (etiqueta, hecho / 1048576.0, total / 1048576.0,
                   hecho / dt / 1024.0), flush=True)
    dt = max(time.time() - inicio, 0.001)
    print("%s: enviados %.1f MB en %.1f s (%.0f kB/s)" %
          (etiqueta, total / 1048576.0, dt, total / dt / 1024.0), flush=True)


def flushear_entrada(ser):
    time.sleep(0.15)
    ser.reset_input_buffer()


def cancelar_pendiente(ser):
    # Limpia cualquier comando o tuberia que haya quedado a medias.
    ser.write(b"\x03\r\n")
    time.sleep(0.3)
    ser.reset_input_buffer()


def modo_probar(ser, mb, imagen=None):
    if imagen:
        with open(imagen, "rb") as f:
            datos = f.read()
    else:
        datos = os.urandom(mb * 1024 * 1024)
    comp = gzip.compress(datos, compresslevel=9)
    b64 = base64.encodebytes(comp)
    print("Prueba: %d MB -> gzip %.2f MB -> base64 %.2f MB" %
          (len(datos) / 1048576.0, len(comp) / 1048576.0, len(b64) / 1048576.0),
          flush=True)
    flushear_entrada(ser)
    ser.write(b"stty -echo\r\n")
    time.sleep(0.2)
    ser.reset_input_buffer()
    ser.write(b"echo RDY_TEST; base64 -d | gzip -d | wc -c; echo END_TEST; stty echo\r\n")
    ok, txt = leer_hasta(ser, r"RDY_TEST", 5)
    if not ok:
        print("FALLO: no llego RDY_TEST:", repr(txt[-300:]))
        return 2
    time.sleep(0.1)
    enviar_b64(ser, b64, "prueba")
    ser.write(b"\x04")
    ok, txt = leer_hasta(ser, r"END_TEST", 60)
    if not ok:
        print("FALLO: no llego END_TEST:", repr(txt[-500:]))
        return 2
    m = re.search(r"\b(\d+)\b", txt)
    if not m:
        print("FALLO: no encontre el contador:", repr(txt[-500:]))
        return 2
    recibidos = int(m.group(1))
    print("Recibidos en la tablet: %d bytes (esperados %d)" % (recibidos, len(datos)))
    if recibidos != len(datos):
        print("FALLO: tamano distinto")
        return 2
    print("PRUEBA OK: no se escribio en la particion")
    return 0


def modo_restaurar(ser, imagen, sha_esperado, reiniciar):
    with open(imagen, "rb") as f:
        datos = f.read()
    if len(datos) != IMAGEN_BYTES:
        print("FALLO: tamano de imagen %d != %d" % (len(datos), IMAGEN_BYTES))
        return 2
    sha_local = hashlib.sha256(datos).hexdigest()
    if sha_local != sha_esperado:
        print("FALLO: sha256 local %s != %s" % (sha_local, sha_esperado))
        return 2
    print("Imagen local OK: %d bytes, sha256 %s" % (len(datos), sha_local))

    # Comprobacion previa: kernel, particion y lectura/escritura.
    flushear_entrada(ser)
    ser.write(b"stty -echo\r\n")
    time.sleep(0.2)
    ser.reset_input_buffer()
    ser.write(b"echo PF_A; cat /sys/class/block/mmcblk0p39/size; echo PF_B; "
              b"cat /sys/class/block/mmcblk0p39/ro; echo PF_C; uname -r; "
              b"echo PF_D; stty echo\r\n")
    ok, txt = leer_hasta(ser, r"PF_D", 8)
    if not ok:
        print("FALLO: preflight incompleto:", repr(txt[-400:]))
        return 3
    try:
        a = txt.split("PF_A", 1)[1]
        sector = a.split("PF_B", 1)[0].strip()
        b = a.split("PF_B", 1)[1]
        ro = b.split("PF_C", 1)[0].strip()
        c = b.split("PF_C", 1)[1]
        krel = c.split("PF_D", 1)[0].strip()
    except Exception as e:
        print("FALLO: no se pudo interpretar preflight:", e, repr(txt[-400:]))
        return 3
    print("Tablet: kernel=%s sector=%s ro=%s" % (krel, sector, ro), flush=True)
    if not re.search(r"\b%d\b" % PART_SECTORES, sector):
        print("FALLO: /dev/mmcblk0p39 no mide 32 MiB")
        return 3
    if "0" not in ro.split():
        print("FALLO: /dev/mmcblk0p39 parece solo lectura")
        return 3
    if not krel.startswith("7.4.0-rc6-next"):
        print("FALLO: la tablet no esta en el kernel Cheip esperado")
        return 3

    comp = gzip.compress(datos, compresslevel=9)
    b64 = base64.encodebytes(comp)
    print("Transferencia: gzip %.2f MB -> base64 %.2f MB" %
          (len(comp) / 1048576.0, len(b64) / 1048576.0), flush=True)

    flushear_entrada(ser)
    ser.write(b"stty -echo\r\n")
    time.sleep(0.2)
    ser.reset_input_buffer()
    cmd = (b"echo RDY_WRITE; base64 -d | gzip -d > /dev/mmcblk0p39; "
           b"rc=$?; sync; echo RCX=$rc; sha256sum /dev/mmcblk0p39; "
           b"echo END_WRITE; stty echo\r\n")
    ser.write(cmd)
    ok, txt = leer_hasta(ser, r"RDY_WRITE", 5)
    if not ok:
        print("FALLO: no llego RDY_WRITE:", repr(txt[-300:]))
        return 3
    time.sleep(0.1)
    enviar_b64(ser, b64, "boot")
    ser.write(b"\x04")
    ok, txt = leer_hasta(ser, r"END_WRITE", 120)
    if not ok:
        print("FALLO: no llego END_WRITE:", repr(txt[-500:]))
        return 3
    m = re.search(r"RCX=(\d+)", txt)
    if not m or m.group(1) != "0":
        print("FALLO: la escritura devolvio error:", repr(txt[-500:]))
        return 3
    m = re.search(r"\b([0-9a-f]{64})\b", txt)
    if not m:
        print("FALLO: no se leyo el sha256 de la particion:", repr(txt[-500:]))
        return 3
    sha_tabla = m.group(1)
    print("sha256 tablet: %s" % sha_tabla)
    print("sha256 imagen: %s" % sha_local)
    if sha_tabla != sha_local:
        print("FALLO: sha256 no coincide. No reinicio.")
        return 3
    print("BOOT VERIFICADO OK")
    if reiniciar:
        time.sleep(0.3)
        ser.write(b"sync; reboot\r\n")
        print("REINICIO ENVIADO")
    return 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--puerto", default="")
    ap.add_argument("--probar", action="store_true")
    ap.add_argument("--usar-imagen", action="store_true")
    ap.add_argument("--mb", type=int, default=2)
    ap.add_argument("--imagen", default=IMAGEN)
    ap.add_argument("--sha", default=IMAGEN_SHA)
    ap.add_argument("--reiniciar", action="store_true")
    a = ap.parse_args()

    puerto = buscar_puerto(a.puerto)
    if not puerto:
        print("FALLO: no encontre la consola serie de la tablet")
        return 2
    print("Puerto: %s" % puerto, flush=True)
    try:
        ser = serial.Serial(puerto, 115200, timeout=0.1, write_timeout=None)
    except Exception as e:
        print("FALLO: no pude abrir %s: %s" % (puerto, e))
        return 2
    try:
        cancelar_pendiente(ser)
        if a.probar:
            return modo_probar(ser, a.mb, a.imagen if a.usar_imagen else None)
        return modo_restaurar(ser, a.imagen, a.sha, a.reiniciar)
    finally:
        try:
            ser.close()
        except Exception:
            pass


if __name__ == "__main__":
    sys.exit(main())
