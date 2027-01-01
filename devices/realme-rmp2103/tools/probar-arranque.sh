#!/bin/sh
# Un experimento completo, de principio a fin:
#   1. escribe la imagen en la particion (PART=boot o recovery)
#   2. comprueba que quedo escrita
#   3. reinicia y mira si arranca
#   4. si no arranca, lee expdb y deja la imagen de fabrica
#
# Uso: ./tools/probar-arranque.sh <imagen.img>
#      PART=recovery ./tools/probar-arranque.sh <imagen.img>
#
# Escribe con dd y root, no con fastboot: en esta tablet
# `fastboot flash recovery` contesta OKAY pero no cambia la particion.
#
# Sale con 0 si arranco, 2 si no arranco (y la de fabrica quedo escrita),
# 3 si no pude escribir o ni leer.
set -u

AQUI=$(cd "$(dirname "$0")/.." && pwd)
RAIZ=$(cd "$AQUI/../../.." && pwd)
SERIE=${SERIE:-6XMVRSMBTSLN4DVK}
PART=${PART:-boot}
FIRM="$RAIZ/backups/realme Pad RMP2103/particiones/firmware-A.05"
COPIA="$RAIZ/backups/realme Pad RMP2103/particiones/copiados-2026-12-15"
case "$PART" in
boot)     FABRICA="$FIRM/boot.img" ;;
recovery) FABRICA="$COPIA/recovery-de-momento.img" ;;
*) echo "PART solo puede ser boot o recovery"; exit 1 ;;
esac
IMG=${1:-}
ESPERA_ADB=${ESPERA_ADB:-150}
if [ -n "${ADB:-}" ]; then :; else ADB="$RAIZ/tools/platform-tools/adb.exe"; fi
if [ ! -x "$ADB" ]; then ADB=/c/Users/PC/Downloads/FIX_DM-Verity/platform-tools/adb.exe; fi

if [ -z "$IMG" ] || [ ! -f "$IMG" ]; then
	echo "Uso: PART=boot|recovery $0 <imagen.img>"
	exit 1
fi
if [ ! -f "$FABRICA" ]; then
	echo "FALLO: falta $FABRICA"
	exit 1
fi

NOMBRE=$(basename "$IMG" .img)
DEST=${DEST:-"$RAIZ/backups/realme Pad RMP2103/datos/$(date +%F)-$NOMBRE"}
mkdir -p "$DEST"

hay_adb() {
	"$ADB" devices 2>/dev/null | tr -d '\r' | grep -q "^$SERIE[	 ]*device"
}
# Escribe la imagen en la particion con root y comprueba la cabecera.
escribir() {
	archivo=$1
	particion=$2
	"$ADB" -s "$SERIE" push "$archivo" /data/local/tmp/experimento.img >/dev/null 2>&1 || return 1
	"$ADB" -s "$SERIE" shell "su 0 -c 'dd if=/data/local/tmp/experimento.img of=/dev/block/by-name/$particion bs=1048576'" >/dev/null 2>&1 || return 1
	"$ADB" -s "$SERIE" shell "su 0 -c 'dd if=/dev/block/by-name/$particion of=/data/local/tmp/leido.img bs=1048576 count=2'" >/dev/null 2>&1 || return 1
	"$ADB" -s "$SERIE" pull /data/local/tmp/leido.img "$DEST/leido.img" >/dev/null 2>&1 || return 1
	head -c 2097152 "$archivo" > "$DEST/esperado.img"
	if cmp -s "$DEST/leido.img" "$DEST/esperado.img"; then return 0; fi
	return 1
}

echo "== 1. imagen y particion"
echo "   $(basename "$IMG")  $(wc -c < "$IMG") bytes"
sha256sum "$IMG" | sed 's/^/   /'
echo "   particion: $PART"

echo "== 2. tablet por adb"
if ! hay_adb; then
	echo "   no hay adb. Enciende la tablet, con root, y vuelve a lanzar."
	exit 3
fi
if ! "$ADB" -s "$SERIE" shell "su 0 -c id" 2>/dev/null | grep -q "uid=0"; then
	echo "   hay adb pero sin root. Hace falta root para escribir."
	exit 3
fi

echo "== 3. escribo y compruebo"
if ! escribir "$IMG" "$PART"; then
	echo "FALLO: la particion no quedo escrita."
	exit 3
fi
echo "   escrito y comprobado (cabecera de 2 MiB igual)"

echo "== 4. reinicio y espero adb (maximo $ESPERA_ADB s)"
"$ADB" -s "$SERIE" reboot
i=0
ARRANCO=0
while [ "$i" -lt "$ESPERA_ADB" ]; do
	if hay_adb; then ARRANCO=1; break; fi
	i=$((i + 1))
	sleep 1
done

if [ "$ARRANCO" -eq 1 ]; then
	echo "   ARRANCO (adb a los $i s)"
	"$ADB" -s "$SERIE" shell "su 0 -c 'cat /dev/block/mmcblk0p8 > /data/local/tmp/expdb.bin'" >/dev/null 2>&1
	"$ADB" -s "$SERIE" pull /data/local/tmp/expdb.bin "$DEST/expdb.bin" >/dev/null 2>&1
	echo "   expdb: $(wc -c < "$DEST/expdb.bin") bytes"
	exit 0
fi

echo "   no arranco. Llamo al vigilante del BROM (sin tocar botones)."
if "$AQUI/tools/vigilar-brom.sh" "$DEST" "$PART" "$FABRICA"; then
	NUEVO=$(ls -t "$DEST"/expdb*.bin 2>/dev/null | head -1)
	if [ -n "$NUEVO" ] && [ -s "$NUEVO" ]; then
		python "$AQUI/tools/expdb-a-texto.py" "$NUEVO" "$DEST" > "$DEST/conversion.log" 2>&1
		echo "   convertido $(basename "$NUEVO"); registros en $DEST/lk.txt"
	fi
	echo "== 5. $PART de fabrica escrita; la tablet reinicia sola"
	exit 2
fi
echo "FALLO: no pude escribir la $PART de fabrica. Deja la tablet y avisame."
exit 3
