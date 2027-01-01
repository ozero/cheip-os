#!/bin/sh
# Lee la particion expdb de la realme Pad y guarda el registro del PreLoader y
# del lk, separado en bloques. NO ESCRIBE NADA EN LA TABLET.
#
# Camino principal: adb con root, leyendo /dev/block/mmcblk0p8 y pasandolo por
# el cable. En esta unit el BROM no responde a los botones (los dos volumenes
# abren el menu de lk), asi que el camino por BROM queda solo de respaldo.
#
# Uso:   ./tools/leer-expdb.sh
#        SERIE=otra ./tools/leer-expdb.sh
set -u

AQUI=$(cd "$(dirname "$0")/.." && pwd)
RAIZ=$(cd "$AQUI/../../.." && pwd)
PART=/dev/block/mmcblk0p8
SERIE=${SERIE:-6XMVRSMBTSLN4DVK}
DEST=${DEST:-"$RAIZ/backups/realme Pad RMP2103/datos/$(date +%F)-expdb"}
DUMP="$DEST/expdb.bin"
LOGM="$DEST/lectura.log"

mkdir -p "$DEST"

# 1. Buscar adb.
if [ -n "${ADB:-}" ]; then
	:
elif command -v adb >/dev/null 2>&1; then
	ADB=adb
elif [ -x /c/Users/PC/Downloads/FIX_DM-Verity/platform-tools/adb.exe ]; then
	ADB=/c/Users/PC/Downloads/FIX_DM-Verity/platform-tools/adb.exe
else
	ADB=
fi

leido=0
if [ -n "$ADB" ] && "$ADB" devices 2>/dev/null | tr -d '\r' | grep -q "^$SERIE[[:space:]]*device"; then
	echo "== 1. tablet por adb: $SERIE"
	if "$ADB" -s "$SERIE" shell "su 0 -c id" 2>/dev/null | grep -q "uid=0"; then
		echo "  ok: root"
		echo "== 2. leyendo $PART por el cable (solo lectura)"
		if "$ADB" -s "$SERIE" exec-out "su 0 -c 'cat $PART'" > "$DUMP" 2> "$LOGM"; then
			tam=$(wc -c < "$DUMP")
			if [ "$tam" -gt 0 ]; then
				echo "  leidos $tam bytes"
				leido=1
			fi
		fi
		if [ "$leido" -ne 1 ]; then
			echo "  fallo al leer por adb. Mira $LOGM"
		fi
	else
		echo "  sin root por adb; no puedo leer la particion"
	fi
else
	echo "== 1. no hay tablet por adb"
fi

# 3. Respaldo: BROM, por si algun dia vuelve a responder.
if [ "$leido" -ne 1 ]; then
	MTK="$RAIZ/tools/mtkclient"
	FIRM="$RAIZ/backups/realme Pad RMP2103/particiones/firmware-A.05"
	AUTH="$FIRM/auth_sv5.auth"
	PRE="$FIRM/preloader_oppo8786_wlan.bin"
	INTENTOS=${INTENTOS:-4}
	echo "== 2b. probando por BROM ($INTENTOS intentos)"
	echo "   apaga la tablet, pulsa Vol+ y Vol- y conecta el cable"
	if [ ! -f "$MTK/mtk.py" ] || [ ! -f "$AUTH" ] || [ ! -f "$PRE" ]; then
		echo "  no puedo usar BROM: falta mtkclient o los ficheros del firmware"
	else
		cd "$MTK" || exit 1
		intento=0
		while [ "$intento" -lt "$INTENTOS" ]; do
			intento=$((intento + 1))
			echo "  intento $intento de $INTENTOS (espera hasta 150 s)"
			timeout 150 python -u mtk.py r expdb "$DUMP" \
				--auth "$AUTH" --preloader "$PRE" > "$LOGM" 2>&1
			rc=$?
			if [ "$rc" -eq 0 ] && [ -s "$DUMP" ]; then
				leido=1
				break
			fi
			tr -d '\000\r' < "$LOGM" | grep -i "preloader" | tail -2 | sed 's/^/    /'
			sleep 2
		done
	fi
fi

if [ "$leido" -ne 1 ]; then
	echo "FALLO: no pude leer expdb ni por adb ni por BROM."
	echo "  por adb hace falta la tablet encendida, con depuracion y root."
	exit 2
fi

# 4. Comprobar el volcado y separar los bloques.
echo "== 3. comprobando y separando"
python "$AQUI/tools/expdb-a-texto.py" "$DUMP" "$DEST" > "$DEST/conversion.log" 2>&1
rc=$?
sed 's/^/  /' "$DEST/conversion.log"
if [ "$rc" -eq 2 ]; then
	echo "  FALLO: el volcado no parece la particion expdb. No lo uso."
	exit 3
elif [ "$rc" -ne 0 ]; then
	echo "  FALLO: no se pudo convertir (codigo $rc)"
	exit 3
fi

echo
echo "LISTO. Nada escrito en la tablet."
echo "  volcado:    $DUMP"
echo "  PreLoader:  $DEST/preloader.txt"
echo "  lk:         $DEST/lk.txt"
echo "  completo:   $DEST/expdb.txt"
