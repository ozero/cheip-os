#!/usr/bin/env python3
"""Espera a la consola serie USB de la tablet (gadget Linux, VID 0525/1d6b),
abre el puerto y le envia un comando de shell. Guarda todo lo recibido.

Uso: python tools/hablar-serie.py <salida.txt> "comando" [--espera 90]
"""
import argparse
import sys
import time

import serial
from serial.tools import list_ports


def buscar(espera):
    fin = time.time() + espera
    while time.time() < fin:
        for p in list_ports.comports():
            if (p.vid or 0) in (0x0525, 0x1d6b) and p.pid not in (0xa4a5,):
                return p.device
        time.sleep(0.2)
    return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("salida")
    ap.add_argument("comando")
    ap.add_argument("--espera", type=int, default=90)
    ap.add_argument("--lee", type=float, default=12.0)
    ap.add_argument("--baud", type=int, default=115200)
    a = ap.parse_args()

    puerto = buscar(a.espera)
    if not puerto:
        print("sin puerto serie nuevo")
        return 2
    ser = None
    for _ in range(60):
        try:
            ser = serial.Serial(puerto, a.baud, timeout=0.2)
            break
        except Exception:
            time.sleep(0.25)
    if ser is None:
        print("no pude abrir %s" % puerto)
        return 3
    print("abierto %s; envio: %s" % (puerto, a.comando), flush=True)
    time.sleep(0.3)
    try:
        ser.reset_input_buffer()
    except Exception:
        pass
    datos = bytearray()
    t0 = time.time()
    enviado = False
    while time.time() - t0 < a.lee:
        if not enviado and time.time() - t0 > 0.6:
            try:
                ser.write(b"\r\n")
                time.sleep(0.2)
                ser.write(a.comando.encode() + b"\r\n")
                enviado = True
            except Exception as e:
                print("escritura:", e)
        try:
            b = ser.read(4096)
        except Exception as e:
            print("lectura:", e)
            break
        if b:
            datos.extend(b)
    try:
        ser.close()
    except Exception:
        pass
    with open(a.salida, "wb") as f:
        f.write(bytes(datos))
    sys.stdout.write(bytes(datos).decode("utf-8", "replace"))
    print("\n--- %d bytes guardados en %s" % (len(datos), a.salida))
    return 0


if __name__ == "__main__":
    sys.exit(main())
