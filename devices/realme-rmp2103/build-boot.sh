#!/bin/sh
# Prepara un initramfs estilo postmarketOS y empaqueta la imagen de arranque.
# No escribe nada en la tablet: solo deja ficheros para probar si arranca.
#
# Uso:  ./build-boot.sh
#       KERNEL=/ruta/Image DTB=/ruta/x.dtb OUT=/ruta/boot.img ./build-boot.sh
#
# Necesita: python3, gzip, curl/tar (para bajar busybox la primera vez).
set -eu

AQUI=$(cd "$(dirname "$0")" && pwd)
RAIZ_TABLETS=$(cd "$AQUI/../../.." && pwd)
TRABAJO=${WORK:-$HOME/pmos-rmp2103}
KERNEL=${KERNEL:-$RAIZ_TABLETS/backups/realme Pad RMP2103/build-2026-12-14/Image}
DTB=${DTB:-$RAIZ_TABLETS/backups/realme Pad RMP2103/build-2026-12-14/mt6768-realme-rmp2103.dtb}
OUT=${OUT:-$TRABAJO/boot-rmp2103-pmos.img}
BB_VERSION=1.37.0-6+b9
BB_URL=http://deb.debian.org/debian/pool/main/b/busybox/busybox-static_${BB_VERSION}_arm64.deb

[ -f "$KERNEL" ] || { echo "No existe el kernel: $KERNEL"; exit 1; }
[ -f "$DTB" ] || { echo "No existe el dtb: $DTB"; exit 1; }

mkdir -p "$TRABAJO"
cd "$TRABAJO"

if [ ! -x busybox ]; then
	echo "== bajo busybox estatico de aarch64 (una vez)"
	curl -sSL -m 180 -o bb.deb "$BB_URL"
	rm -rf bbroot && mkdir bbroot
	ar x bb.deb
	tar -xJf data.tar.xz -C bbroot
	cp bbroot/usr/bin/busybox busybox
	chmod +x busybox
fi

echo "== 1. arbol del initramfs"
rm -rf rd
mkdir -p rd/bin rd/dev rd/proc rd/sys rd/tmp rd/run rd/etc rd/lib/firmware
if [ -n "${TOUCH_FW:-}" ]; then
	[ -f "$TOUCH_FW" ] || { echo "No existe el firmware de touch: $TOUCH_FW"; exit 1; }
	cp "$TOUCH_FW" rd/lib/firmware/FW_HX83102E_TXD.bin
fi
cp busybox rd/bin/busybox
chmod 755 rd/bin/busybox
for a in sh mount cat echo ls uname dmesg sleep grep sed blkid switch_root cttyhack setsid mdev find head mkdir ln dd strings hexdump devmem; do
	ln -sf busybox "rd/bin/$a"
done
# El watchdog de MediaTek queda activo desde lk con 31 s; este programa pide
# apagarlo (WDIOS_DISABLECARD) porque escribirle no lo recarga (E33).
CC=${CROSS_COMPILE:-aarch64-linux-gnu-}gcc
"$CC" -static -O2 -s -o rd/bin/feed-watchdog "$AQUI/tools/feed-watchdog.c"
cat > rd/init <<'EOS'
#!/bin/sh
# Initramfs de prueba: arranca, mantiene vivo el watchdog, monta la consola
# serie USB (ttyGS0, gadget g_serial que ya trae el kernel) y deja una shell.
export PATH=/bin:/sbin
export HOME=/

mount -t proc     proc     /proc 2>/dev/null
mount -t sysfs    sysfs    /sys 2>/dev/null
mount -t devtmpfs devtmpfs /dev 2>/dev/null

# Apaga el watchdog que deja lk encendido a 31 s.
if [ -x /bin/feed-watchdog ]; then
	/bin/feed-watchdog &
fi
# El PreLoader habilita el reset del AP pedido por SSPM (MTK_WDT_REQ_MODE,
# bit 16 = 0x10000), y SSPM lo pide a los ~40 s si nadie lo atiende. Se quita
# esa peticion; E34 probo que asi la tablet pasa de 31 s sin reiniciar.
if [ -x /bin/devmem ]; then
	req=$(devmem 0x10007030 32 2>/dev/null)
	if [ -n "$req" ]; then
		nuevo=$(( (req & ~0x10000) | 0x33000000 ))
		devmem 0x10007030 32 0x$(printf '%x' $nuevo) 2>/dev/null
		req2=$(devmem 0x10007030 32 2>/dev/null)
		echo "<6>cheip-wdt: REQ_MODE $req -> $req2" > /dev/kmsg 2>/dev/null
	fi
	m=$(devmem 0x10007000 32 2>/dev/null)
	l=$(devmem 0x10007004 32 2>/dev/null)
	echo "<6>cheip-wdt: WDT_MODE=$m WDT_LENGTH=$l" > /dev/kmsg 2>/dev/null
fi

# Monta pstore pronto para que el kernel guarde el log aunque luego cambie de raiz.
mkdir -p /sys/fs/pstore
mount -t pstore pstore /sys/fs/pstore 2>/dev/null
echo "<6>cheip-pstore: pstore_blk escribe en expdb" > /dev/kmsg 2>/dev/null

# Arranque persistente: si la particion cache (mmcblk0p45) tiene un rootfs ext4
# con /sbin/init, se cambia a ella (switch_root) y Alpine arranca.
# Si falla, se sigue con el initramfs de prueba (consola USB) como antes.
if [ -b /dev/mmcblk0p45 ]; then
    mkdir -p /newroot
    if mount -t ext4 -o rw /dev/mmcblk0p45 /newroot 2>/dev/null; then
        if [ -x /newroot/sbin/init ]; then
            exec switch_root /newroot /sbin/init
        fi
        umount /newroot 2>/dev/null
    fi
fi

informe() {
	echo
	echo "=== Cheip OS: initramfs de prueba ==="
	echo "uptime: $(cat /proc/uptime 2>/dev/null)"
	uname -a
	echo "cmdline: $(cat /proc/cmdline 2>/dev/null)"
	if [ -r /proc/device-tree/model ]; then
		echo "modelo: $(cat /proc/device-tree/model)"
	fi
	echo "--- almacenamiento ---"
	ls /dev/mmcblk* 2>/dev/null | head -20
	echo "--- usb gadget ---"
	echo "udc: $(ls /sys/class/udc 2>/dev/null)"
	ls -l /dev/ttyGS* 2>/dev/null
	echo "--- memoria ---"
	grep -E "MemTotal|MemFree" /proc/meminfo
	echo "--- fin del informe ---"
	echo
}

# El gadget (g_serial) tarda unos segundos en crear /dev/ttyGS0.
i=0
while [ $i -lt 40 ] && [ ! -c /dev/ttyGS0 ]; do
	i=$((i + 1))
	sleep 1
done

if [ -c /dev/ttyGS0 ]; then
	exec </dev/ttyGS0 >/dev/ttyGS0 2>&1
	# El PC solo recibe datos cuando abre el COM; repetimos el informe.
	( while true; do informe; sleep 5; done ) &
fi
# La shell lee y escribe directo en ttyGS0 (ya es stdin/stdout).
exec /bin/sh
EOS
chmod 755 rd/init

echo "== 2. cpio y gzip"
python3 "$RAIZ_TABLETS/tools/crear-cpio.py" rd ramdisk.cpio
gzip -9 -c ramdisk.cpio > ramdisk.cpio.gz
gzip -9 -c "$KERNEL" > kernel.gz

echo "== 3. imagen de arranque"
python3 "$RAIZ_TABLETS/tools/mkbootimg.py" \
	--kernel kernel.gz --ramdisk ramdisk.cpio.gz --dtb "$DTB" \
	--header_version 2 --pagesize 2048 \
	--base 0x40000000 --kernel_offset 0x00080000 \
	--ramdisk_offset 0x07c80000 --tags_offset 0x0bc80000 \
	--dtb_offset 0x0bc80000 \
	--cmdline "bootopt=64S3,32N2,64N2 console=tty0 console=ttyS0,921600n8 console=ttyGS0,115200n8 earlycon panic=-1 pstore_blk.blkdev=179:8 pstore_blk.kmsg_size=256 pstore_blk.console_size=256 pstore_blk.pmsg_size=64 pstore_blk.best_effort=y" \
	--os_version 11.0.0 --os_patch_level 2022-01 \
	-o "$OUT"

echo "== 4. comprobaciones"
python3 - "$OUT" "$DTB" ramdisk.cpio <<'PY'
import os, struct, sys
img, dtb, cpio = sys.argv[1], sys.argv[2], sys.argv[3]

def u32(b, o):
    return struct.unpack("<I", b[o:o + 4])[0]

d = open(img, "rb").read()
fallos = 0

def mira(ok, texto):
    global fallos
    print(("  ok: " if ok else "  FALLO: ") + texto)
    if not ok:
        fallos += 1

mira(d[:8] == b"ANDROID!", "cabecera ANDROID!")
k = u32(d, 8); r = u32(d, 16); ver = u32(d, 40)
dtbsz = u32(d, 1648)
mira(ver == 2, "cabecera version 2")
nulo = bytes([0])
cmdl = d[64:64 + 1536].split(nulo)[0].decode(errors="replace")
mira(cmdl.startswith("bootopt=64S3,32N2,64N2"), "cmdline empieza por bootopt=64S3,32N2,64N2")
dtbaddr = struct.unpack("<Q", d[1652:1660])[0]
mira(u32(d, 12) == 0x40080000 and u32(d, 20) == 0x47c80000 and u32(d, 32) == 0x4bc80000 and dtbaddr == 0x4bc80000,
     "direcciones de MTK: kernel 0x%08x ramdisk 0x%08x tags 0x%08x dtb 0x%08x" % (u32(d, 12), u32(d, 20), u32(d, 32), dtbaddr))
mira("console=ttyGS0,115200n8" in cmdl and "panic=-1" in cmdl and "pstore_blk.blkdev=179:8" in cmdl,
     "cmdline lleva ttyGS0, panic=-1 y pstore_blk")
mira(chr(92) + "n" not in cmdl, "cmdline sin saltos de linea literales")
mira(k > 1000000, "kernel dentro: %d bytes" % k)
mira(r > 100000, "ramdisk dentro: %d bytes" % r)
mira(dtbsz == os.path.getsize(dtb), "dtb dentro: %d bytes (igual que el compilado)" % dtbsz)
mira(os.path.getsize(img) < 33554432, "cabe en la particion boot: %d de 33554432 bytes" % os.path.getsize(img))

c = open(cpio, "rb").read()
mira(b"init" in c and b"bin/busybox" in c, "init y busybox dentro del cpio")
if os.environ.get("TOUCH_FW"):
    mira(b"lib/firmware/FW_HX83102E_TXD.bin" in c, "firmware de touch dentro del cpio")
mira(b"TRAILER!!!" in c, "cpio terminado con TRAILER")
sys.exit(1 if fallos else 0)
PY

echo
echo "LISTO: $OUT"
ls -la "$OUT" | awk '{print "  " $5 " bytes"}'
