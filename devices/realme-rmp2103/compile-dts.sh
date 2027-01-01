#!/bin/sh
# Compila el device tree de la realme Pad (RMP2103) y comprueba el .dtb.
#
# Uso:   ./compile-dts.sh
#        KERNEL_TREE=/otra/ruta ./compile-dts.sh
#        OUT=/tmp/otro.dtb ./compile-dts.sh
#
# Necesita: cpp, dtc y fdtget (paquete device-tree-compiler) y el arbol
# mt6768-mainline/linux. Si el arbol no esta, el script dice como bajarlo.
set -eu

AQUI=$(cd "$(dirname "$0")" && pwd)
ARBOL=${KERNEL_TREE:-$HOME/mt6768}
SALIDA=${OUT:-/tmp/rmp2103.dtb}
DTS=mt6768-realme-rmp2103.dts
MEDIATEK="$ARBOL/arch/arm64/boot/dts/mediatek"
SALIDA_ABS=$(case $SALIDA in /*) echo "$SALIDA" ;; *) echo "$AQUI/$SALIDA" ;; esac)

fallos=0
ok() { echo "  ok: $1"; }
fallo() { echo "  FALLO: $1"; fallos=$((fallos + 1)); }

if [ ! -d "$MEDIATEK" ]; then
	echo "No encuentro el arbol del kernel en: $ARBOL"
	echo "Bajalo asi (una vez):"
	echo "  git clone --depth 1 --filter=blob:none --sparse -b cleanup \\"
	echo "      https://github.com/mt6768-mainline/linux $ARBOL"
	echo "  cd $ARBOL"
	echo "  git sparse-checkout set arch/arm64/boot/dts include/dt-bindings"
	echo "  git sparse-checkout add include/uapi"
	exit 1
fi

for herramienta in cpp dtc fdtget; do
	command -v "$herramienta" >/dev/null 2>&1 || {
		echo "Falta $herramienta. Instala device-tree-compiler y gcc."
		exit 1
	}
done

echo "== 1. copiar $DTS al arbol"
cp "$AQUI/$DTS" "$MEDIATEK/$DTS"
echo "  $MEDIATEK/$DTS"
COMPAT=mt6768-realme-rmp2103-lk-compat.dtsi
if [ -f "$AQUI/$COMPAT" ]; then
	cp "$AQUI/$COMPAT" "$MEDIATEK/$COMPAT"
	echo "  $MEDIATEK/$COMPAT"
fi

echo "== 2. preprocesar con cpp"
PRE=$(mktemp)
trap 'rm -f "$PRE" "$PRE.avisos"' EXIT INT TERM
(cd "$ARBOL" && cpp -nostdinc -I include -I include/uapi -I arch/arm64/boot/dts \
	-x assembler-with-cpp -undef -D__DTS__ -o "$PRE" \
	"arch/arm64/boot/dts/mediatek/$DTS")
echo "  $(wc -c < "$PRE") bytes"

echo "== 3. compilar con dtc"
if ! dtc -I dts -O dtb -o "$SALIDA_ABS" "$PRE" 2> "$PRE.avisos"; then
	echo "dtc fallo:"
	cat "$PRE.avisos"
	exit 1
fi
echo "  $(wc -c < "$SALIDA_ABS") bytes -> $SALIDA_ABS"

# Los avisos del propio mt6768.dtsi y del compat generado no son cosa nuestra.
# (lk-compat.dtsi define /__symbols__:gpio = "/gpio@10005000" y dtc avisa
# porque el nombre de la propiedad empieza por "gpio" y no es una celda.)
if grep -v -e 'mt6768.dtsi' -e 'lk-compat.dtsi' "$PRE.avisos" | grep -q .; then
	echo "  avisos en nuestro archivo:"
	grep -v -e 'mt6768.dtsi' -e 'lk-compat.dtsi' "$PRE.avisos" | sed 's/^/    /'
	fallo "dtc dio avisos sobre $DTS"
else
	ok "sin avisos en $DTS (los de mt6768.dtsi y lk-compat se ignoran)"
fi

echo "== 4. comprobar el .dtb"
[ -s "$SALIDA_ABS" ] || fallo ".dtb vacio"

leer() { fdtget -t s "$SALIDA_ABS" "$1" "$2" 2>/dev/null || echo "(no existe)"; }
estado() {
	valor=$(leer "$1" status)
	if [ "$valor" = "$2" ]; then ok "$1 -> $2"; else fallo "$1 deberia ser $2 y es $valor"; fi
}

[ "$(leer / model)" = "realme Pad (RMP2103)" ] && ok "model" || fallo "model"
compatible=$(leer / compatible)
case $compatible in
	realme,rmp2103*mediatek,mt6768*) ok "compatible" ;;
	*) fallo "compatible: $compatible" ;;
esac

# Lo que aun no tiene driver en mainline tiene que estar apagado.
estado /soc/i2c@11016000/charger@6b disabled
estado /soc/i2c@11004000/usb-pd@37 disabled
estado /soc/i2c@1100d000/speaker-amp@34 disabled
estado /soc/mmc@11240000 disabled

# Lo que sabemos de verdad tiene que estar encendido.
estado /soc/mmc@11230000 okay
estado /soc/usb@11200000 okay
estado /soc/dsi-phy@11c80000 okay
estado /soc/dsi@14014000/panel@0 okay
estado /soc/i2c@11004000/backlight@36 okay
estado /soc/i2c@11004000/bias@3e okay
estado /soc/spi@11012000 okay
estado /soc/spi@11012000/touch@0 okay

echo
if [ "$fallos" -eq 0 ]; then
	echo "TODO BIEN: $SALIDA_ABS"
	exit 0
fi
echo "HAY $fallos FALLOS"
exit 1
