// SPDX-License-Identifier: GPL-2.0
/*
 * Apaga el watchdog de MediaTek que deja activo el cargador lk (31 s).
 * E33 mostro que escribirle no lo recarga (ACPI/WDT del SoC sigue disparando).
 * Aqui se abre /dev/watchdog y se pide WDIOS_DISABLECARD; si el driver lo
 * permite (nowayout=0), mtk_wdt_stop borra WDT_MODE_EN y la tablet ya no
 * reinicia. El fd se queda abierto para que el kernel no lo rearme.
 * Uso: feed-watchdog
 */
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>
#include <linux/watchdog.h>

static void aviso(const char *texto)
{
	int fd = open("/dev/kmsg", O_WRONLY);

	if (fd >= 0) {
		write(fd, texto, strlen(texto));
		close(fd);
	}
}

int main(void)
{
	const char *dev = "/dev/watchdog";
	int fd = -1;
	int i;
	int opcion = WDIOS_DISABLECARD;
	int r;
	char msg[128];

	for (i = 0; i < 120 && fd < 0; i++) {
		fd = open(dev, O_WRONLY);
		if (fd < 0)
			usleep(500000);
	}
	if (fd < 0) {
		perror("feed-watchdog: open");
		return 1;
	}

	r = ioctl(fd, WDIOC_SETOPTIONS, &opcion);
	snprintf(msg, sizeof(msg),
		 "cheip-wdt: WDIOS_DISABLECARD=%d errno=%d\n", r, r < 0 ? errno : 0);
	aviso(msg);
	if (r < 0)
		perror("feed-watchdog: ioctl");

	/* Mantener el fd abierto: si se cierra sin magia, el core no lo rearma,
	 * pero asi evitamos que otro proceso lo abra y lo vuelva a arrancar. */
	for (;;)
		pause();
}
