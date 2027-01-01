#!/usr/bin/env python3
"""Espera a que aparezca un puerto COM nuevo (consola serie USB de la tablet)
y guarda todo lo que llega por el.

Uso: python tools/vigilar-serie-usb.py <salida.txt> [--espera 180] [--captura 90]

  --espera   segundos maximos esperando el COM nuevo
  --captura  segundos maximos leyendo una vez que aparecio

No abre puertos que ya existieran antes de arrancar.
"""
import argparse
import os
import sys
import time

import serial
from serial.tools import list_ports


def puertos():
    return {p.device for p in list_ports.comports()}


def main():
    p = argparse.ArgumentParser()
    p.add_argument("salida")
    p.add_argument("--espera", type=int, default=180)
    p.add_argument("--captura", type=int, default=90)
    p.add_argument("--baud", type=int, default=115200)
    a = p.parse_args()

    viejos = puertos()
    carpeta = os.path.dirname(os.path.abspath(a.salida))
    os.makedirs(carpeta, exist_ok=True)
    f = open(a.salida, "ab", buffering=0)

    def log(t):
        s = ("[vigilar %s] %s\n" % (time.strftime("%H:%M:%S"), t)).encode()
        print(s.decode().rstrip(), flush=True)
        f.write(s)

    log("puertos ahora: %s" % (sorted(viejos) or "ninguno"))
    inicio = time.time()
    nuevo = None
    seen = set()
    candidatos = []
    ser = None
    while time.time() - inicio < a.espera and ser is None:
        ahora = puertos()
        for d in sorted(ahora - viejos):
            if d in seen:
                continue
            seen.add(d)
            p_ = next(x for x in list_ports.comports() if x.device == d)
            if (p_.vid or 0) == 0x0e8d:
                log("ignoro %s (preloader mediatek)" % d)
                continue
            log("puerto nuevo: %s vid=%04x pid=%04x %s" %
                (d, p_.vid or 0, p_.pid or 0, p_.description or ""))
            candidatos.append(d)
        while candidatos and ser is None:
            d = candidatos.pop(0)
            for _ in range(20):
                try:
                    ser = serial.Serial(d, a.baud, timeout=0.2)
                    nuevo = d
                    break
                except Exception as e:
                    log("abrir fallo (%s): %s" % (d, e))
                    time.sleep(0.5)
            if ser is None:
                log("no pude abrir %s; sigo esperando" % d)
        time.sleep(0.25)

    if ser is None:
        log("sin puerto serie nuevo en %d s" % a.espera)
        f.close()
        return 2

    log("abierto %s a %d baud" % (nuevo, a.baud))
    t0 = time.time()
    total = 0
    try:
        while time.time() - t0 < a.captura:
            try:
                data = ser.read(4096)
            except Exception as e:
                log("lectura: %s (reabro)" % e)
                try:
                    ser.close()
                    ser = serial.Serial(nuevo, a.baud, timeout=0.2)
                except Exception as e2:
                    log("reabrir fallo: %s" % e2)
                    time.sleep(1)
                continue
            if data:
                f.write(data)
                total += len(data)
                sys.stdout.buffer.write(data)
                sys.stdout.buffer.flush()
    except KeyboardInterrupt:
        pass
    finally:
        try:
            ser.close()
        except Exception:
            pass
        log("fin: %d bytes en %s" % (total, a.salida))
        f.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
