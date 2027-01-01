#!/bin/sh
# Vigila el USB hasta ver el BROM o el preloader y, en cuanto aparece, hace UNA sola sesion
# de mtkclient que lee expdb, escribe la imagen de vuelta en su particion y
# reinicia la tablet. No toca botones.
#
# Reglas:
#  - Nunca borra un expdb. Cada lectura va a un fichero nuevo (expdb.bin,
#    expdb-2.bin, expdb-3.bin...) en la carpeta de datos.
#  - Sale en cuanto ve "Wrote" en el registro de mtkclient.
#
# Uso: ./tools/vigilar-brom.sh <carpeta-datos> [particion] [imagen]
#   particion por defecto: boot
#   imagen por defecto:    boot.img de fabrica
set -u

AQUI=$(cd "$(dirname "$0")/.." && pwd)
RAIZ=$(cd "$AQUI/../../.." && pwd)
FIRM="$RAIZ/backups/realme Pad RMP2103/particiones/firmware-A.05"
MTK="$RAIZ/tools/mtkclient"
DEST=${1:-}
PART=${2:-boot}
IMG=${3:-$FIRM/boot.img}
ESPERA=${ESPERA_BROM:-600}

if [ -z "$DEST" ] || [ ! -f "$IMG" ]; then
	echo "Uso: $0 <carpeta-datos> [particion] [imagen]"
	exit 1
fi
case "$DEST" in
/*) : ;;
*) DEST="$(pwd)/$DEST" ;;
esac
mkdir -p "$DEST"

# mtk.py no acepta espacios en las rutas, y el Escritorio los tiene. Los
# ficheros que se pasan a mtkclient viven en una carpeta temporal sin espacios.
TRAB=${TRABAJO:-/c/Users/PC/AppData/Local/Temp/brom-vigia}
mkdir -p "$TRAB"
cp -f "$FIRM/auth_sv5.auth" "$TRAB/auth_sv5.auth" || exit 1
cp -f "$FIRM/preloader_oppo8786_wlan.bin" "$TRAB/preloader.bin" || exit 1
cp -f "$IMG" "$TRAB/vuelta.img" || exit 1

# Nombre libre para el volcado: no se pisa ninguno anterior.
n=0
while : ; do
	if [ "$n" -eq 0 ]; then NOMBRE=expdb.bin ; else NOMBRE="expdb-$((n + 1)).bin" ; fi
	[ -s "$DEST/$NOMBRE" ] || [ -s "$TRAB/$NOMBRE" ] || break
	n=$((n + 1))
done
VOLCADO="$TRAB/$NOMBRE"
rm -f "$VOLCADO"

printf 'r expdb C:/Users/PC/AppData/Local/Temp/brom-vigia/%s\nw %s C:/Users/PC/AppData/Local/Temp/brom-vigia/vuelta.img\nreset\n' \
	"$NOMBRE" "$PART" > "$TRAB/cmds.txt"

echo "   particion: $PART"
echo "   vuelta:    $(basename "$IMG") ($(wc -c < "$IMG") bytes)"
echo "   expdb:     $DEST/$NOMBRE"
echo "   vigilando el BROM y el preloader (maximo $ESPERA s)"

inicio=$(date +%s)
while : ; do
	ahora=$(date +%s)
	[ $((ahora - inicio)) -lt "$ESPERA" ] || { echo "TIEMPO AGOTADO: no vi el BROM"; exit 1; }
	# Un solo PowerShell espera al BROM y sale en cuanto lo ve.
	powershell.exe -NoProfile -Command 'while($true){ $d = Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -match "VID_0E8D&PID_(0003|2000|2001|20FF)" }; if ($d) { exit 0 }; Start-Sleep -Milliseconds 300 }'
	[ $? -eq 0 ] || continue
	echo "   BROM a los $(( $(date +%s) - inicio )) s"
	( cd "$MTK" && timeout 90 python -u mtk.py script "$TRAB/cmds.txt" \
		--auth "$TRAB/auth_sv5.auth" --preloader "$TRAB/preloader.bin" > "$TRAB/mtk.log" 2>&1 )
	if [ -s "$VOLCADO" ]; then
		cp -f "$VOLCADO" "$DEST/$NOMBRE"
		printf '%s
' "$NOMBRE" > "$DEST/ultimo-expdb.txt"
		echo "   expdb leido: $(wc -c < "$DEST/$NOMBRE") bytes"
	fi
	if grep -q "Wrote" "$TRAB/mtk.log" 2>/dev/null; then
		cp -f "$VOLCADO" "$DEST/$NOMBRE" 2>/dev/null
		grep -i "wrote" "$TRAB/mtk.log" | tail -1 | sed 's/^/   /'
		echo "LISTO: $PART de vuelta escrita. La tablet reinicia sola."
		exit 0
	fi
	echo "   sesion cortada; sigo mirando el USB"
done
