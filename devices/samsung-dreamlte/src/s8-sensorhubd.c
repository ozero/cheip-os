// s8-sensorhubd: native driver for the Galaxy S8 sensor hub (Broadcom BCM4774).
//
// Powers the hub, loads Samsung's firmware patch into its RAM, and talks SSP
// to it over the 477x transport on SPI. No Android code: protocol from
// re/lhd-protocol.md (static analysis of lhd) and Samsung's GPL kernel
// drivers (drivers/sensorhub/brcm). Values go to /run/s8-sensors/<name>.
//
// The daemon sleeps in poll() on the hub's host_req line (it rises when the
// hub has data and falls once it is read).
//
//   s8-sensorhubd [-p patch] [-v] [-s type:ms ...]
//     default sensors: accel 200 ms, light 1000 ms, prox 1000 ms, pressure 5000 ms

#include <errno.h>
#include <fcntl.h>
#include <linux/gpio.h>
#include <linux/i2c-dev.h>
#include <linux/i2c.h>
#include <linux/spi/spidev.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include <dirent.h>

static int verbose;
#define LOG(...) do { fprintf(stderr, __VA_ARGS__); fputc('\n', stderr); } while (0)
#define DBG(...) do { if (verbose) LOG(__VA_ARGS__); } while (0)
#define DIE(...) do { LOG(__VA_ARGS__); cleanup(); exit(1); } while (0)

static void cleanup(void);

static double now(void)
{
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return t.tv_sec + t.tv_nsec / 1e9;
}

static void msleep(int ms) { usleep(ms * 1000); }

/* ---------------------------------------------------------------- GPIO */
/* banks: CON +0, DAT +4, PUD +8 (mainline pinctrl-exynos-arm64.c, checked
 * against the vendor DT) */
#define GPA2 0x164B0060u
#define GPA3 0x164B0080u
#define GPA4 0x164B00A0u
#define GPE6 0x109800E0u
#define GPE2 0x10980100u
#define GPF0 0x10980160u
#define GPI1 0x11050020u

struct pin { uint32_t bank; int idx; const char *chip; };
static const struct pin P_PWR_EN = { GPA4, 6, "gpa4" };
static const struct pin P_NSTDBY = { GPF0, 3, "gpf0" };
static const struct pin P_HOSTREQ = { GPA3, 4, "gpa3" };
static const struct pin P_MCUREQ = { GPE6, 1, "gpe6" };
static const struct pin P_MCURESP = { GPI1, 5, "gpi1" };
static const struct pin P_MISO = { GPE2, 4, "gpe2" };

static int memfd = -1;
static volatile uint8_t *maps[8];
static uint32_t mapbase[8];

static volatile uint32_t *reg(uint32_t addr)
{
	uint32_t base = addr & ~0xFFFu;
	int i;
	for (i = 0; i < 8 && maps[i]; i++)
		if (mapbase[i] == base)
			return (volatile uint32_t *)(maps[i] + (addr - base));
	if (i == 8)
		DIE("too many maps");
	void *m = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, memfd, base);
	if (m == MAP_FAILED)
		DIE("mmap %#x: %s", base, strerror(errno));
	maps[i] = m;
	mapbase[i] = base;
	return (volatile uint32_t *)(maps[i] + (addr - base));
}

static void field(uint32_t addr, int shift, int width, uint32_t v)
{
	volatile uint32_t *r = reg(addr);
	uint32_t m = ((1u << width) - 1) << shift;
	*r = (*r & ~m) | (v << shift);
}

static void pin_cfg(const struct pin *p, int func, int pud)
{
	field(p->bank, p->idx * 4, 4, func);
	if (pud >= 0)
		field(p->bank + 8, p->idx * 2, 2, pud);
}

static void pin_set(const struct pin *p, int v) { field(p->bank + 4, p->idx, 1, v); }
static int pin_get(const struct pin *p) { return (*reg(p->bank + 4) >> p->idx) & 1; }

/* saved pin registers, restored on exit */
static uint32_t saved_regs[7][3];
static const uint32_t saved_banks[7] = { GPA2, GPA3, GPA4, GPE6, GPE2, GPF0, GPI1 };

static void pins_save(void)
{
	for (int b = 0; b < 7; b++)
		for (int o = 0; o < 3; o++)
			saved_regs[b][o] = *reg(saved_banks[b] + o * 4);
}

static void pins_restore(void)
{
	for (int b = 0; b < 7; b++)
		for (int o = 0; o < 3; o++)
			*reg(saved_banks[b] + o * 4) = saved_regs[b][o];
}

/* host_req edge events through the gpio chardev (v2 uAPI) */
static int hostreq_fd = -1;

static int open_chip(const char *label)
{
	DIR *d = opendir("/dev");
	struct dirent *e;
	int found = -1;
	while (d && (e = readdir(d))) {
		if (strncmp(e->d_name, "gpiochip", 8))
			continue;
		char path[64];
		snprintf(path, sizeof path, "/dev/%s", e->d_name);
		int fd = open(path, O_RDWR | O_CLOEXEC);
		if (fd < 0)
			continue;
		struct gpiochip_info info;
		if (!ioctl(fd, GPIO_GET_CHIPINFO_IOCTL, &info) && !strcmp(info.label, label)) {
			found = fd;
			break;
		}
		close(fd);
	}
	if (d)
		closedir(d);
	return found;
}

static void hostreq_open(void)
{
	int chip = open_chip(P_HOSTREQ.chip);
	if (chip < 0)
		DIE("no gpiochip %s", P_HOSTREQ.chip);
	struct gpio_v2_line_request req = { 0 };
	req.offsets[0] = P_HOSTREQ.idx;
	req.num_lines = 1;
	req.config.flags = GPIO_V2_LINE_FLAG_INPUT | GPIO_V2_LINE_FLAG_EDGE_RISING;
	snprintf(req.consumer, sizeof req.consumer, "s8-sensorhubd");
	if (ioctl(chip, GPIO_V2_GET_LINE_IOCTL, &req) < 0)
		DIE("request host_req: %s", strerror(errno));
	close(chip);
	hostreq_fd = req.fd;
	fcntl(hostreq_fd, F_SETFL, fcntl(hostreq_fd, F_GETFL) | O_NONBLOCK);
	field(P_HOSTREQ.bank + 8, P_HOSTREQ.idx * 2, 2, 1);	/* pull-down as in Samsung's DT */
}

static int hostreq_level(void)
{
	struct gpio_v2_line_values v = { .mask = 1 };
	if (ioctl(hostreq_fd, GPIO_V2_LINE_GET_VALUES_IOCTL, &v) < 0)
		return pin_get(&P_HOSTREQ);
	return v.bits & 1;
}

static void hostreq_drain(void)
{
	struct gpio_v2_line_event ev[16];
	while (read(hostreq_fd, ev, sizeof ev) > 0)
		;
}

/* ---------------------------------------------------------------- PMIC LDO38 */
static int pmic_fd = -1;
static int ldo38_saved = -1;
#define L38CTRL 0x63

static int pmic_rw(int reg_, int val)
{
	union i2c_smbus_data d;
	struct i2c_smbus_ioctl_data a = { .read_write = val < 0 ? I2C_SMBUS_READ : I2C_SMBUS_WRITE,
					  .command = reg_, .size = I2C_SMBUS_BYTE_DATA, .data = &d };
	if (val >= 0)
		d.byte = val;
	if (ioctl(pmic_fd, I2C_SMBUS, &a) < 0)
		return -1;
	return val < 0 ? d.byte : 0;
}

static void pmic_open(void)
{
	DIR *d = opendir("/sys/bus/i2c/devices");
	struct dirent *e;
	int bus = -1;
	while (d && (e = readdir(d))) {
		char path[300], name[64] = "";
		if (strncmp(e->d_name, "i2c-", 4))
			continue;
		snprintf(path, sizeof path, "/sys/bus/i2c/devices/%s/name", e->d_name);
		FILE *f = fopen(path, "r");
		if (f && fgets(name, sizeof name, f) && !strcmp(name, "ACPM PMIC\n"))
			bus = atoi(e->d_name + 4);
		if (f)
			fclose(f);
	}
	if (d)
		closedir(d);
	if (bus < 0)
		DIE("no ACPM PMIC i2c bus");
	char dev[32];
	snprintf(dev, sizeof dev, "/dev/i2c-%d", bus);
	pmic_fd = open(dev, O_RDWR | O_CLOEXEC);
	if (pmic_fd < 0 || ioctl(pmic_fd, I2C_SLAVE_FORCE, 0x01) < 0)
		DIE("%s: %s", dev, strerror(errno));
}

/* ---------------------------------------------------------------- SPI / SSI */
static int spi_fd = -1;
static uint32_t spi_hz = 8000000;

static int spi_xfer(const uint8_t *tx, uint8_t *rx, int len)
{
	struct spi_ioc_transfer t = { .tx_buf = (uintptr_t)tx, .rx_buf = (uintptr_t)rx, .len = len,
				      .speed_hz = spi_hz, .bits_per_word = 8 };
	return ioctl(spi_fd, SPI_IOC_MESSAGE(1), &t) < 0 ? -1 : 0;
}

/* the hub's spidev node, found by modalias: SPI bus numbers move when other
 * controllers are enabled (the camera companion took spi0 in build #30) */
static void spi_open(void)
{
	char dev[64] = "", path[300], alias[64];
	DIR *d = opendir("/sys/bus/spi/devices");
	struct dirent *e;

	while (d && (e = readdir(d))) {
		FILE *f;

		if (e->d_name[0] == '.')
			continue;
		snprintf(path, sizeof path, "/sys/bus/spi/devices/%s/modalias", e->d_name);
		f = fopen(path, "r");
		if (f && fgets(alias, sizeof alias, f) && !strcmp(alias, "spi:bcm4774-sensorhub\n"))
			snprintf(dev, sizeof dev, "/dev/spidev%s", e->d_name + 3);
		if (f)
			fclose(f);
	}
	if (d)
		closedir(d);
	if (!dev[0])
		DIE("no spi:bcm4774-sensorhub device (kernel without patch 0013?)");
	spi_fd = open(dev, O_RDWR | O_CLOEXEC);
	if (spi_fd < 0)
		DIE("%s: %s (bind it to spidev)", dev, strerror(errno));
	uint8_t mode = SPI_MODE_3;
	ioctl(spi_fd, SPI_IOC_WR_MODE, &mode);
	ioctl(spi_fd, SPI_IOC_WR_MAX_SPEED_HZ, &spi_hz);
}

/* raw byte pipe = what /dev/ttyBCM is to lhd: write [0x00, data], read [0x20] */
static int ssi_write(const uint8_t *d, int n)
{
	uint8_t tx[256], rx[256];
	while (n > 0) {
		int k = n > 255 ? 255 : n;
		tx[0] = 0x00;
		memcpy(tx + 1, d, k);
		if (spi_xfer(tx, rx, k + 1))
			return -1;
		d += k;
		n -= k;
	}
	return 0;
}

static int ssi_read(uint8_t *out, int max)
{
	uint8_t tx[256] = { 0x20 }, rx[256];
	int got = 0;
	for (int i = 0; i < 64 && got < max; i++) {
		if (spi_xfer(tx, rx, 2) || rx[0] || !rx[1])
			break;
		int n = rx[1] > 254 ? 254 : rx[1];
		if (spi_xfer(tx, rx, n + 2) || rx[0])
			break;
		if (rx[1] < n)
			n = rx[1];
		if (got + n > max)
			n = max - got;
		memcpy(out + got, rx + 2, n);
		got += n;
	}
	return got;
}

static void hello(void)
{
	pin_set(&P_MCUREQ, 1);
	for (int i = 0; i < 100 && !pin_get(&P_MCURESP); i++)
		usleep(1000);
}

static void bye(void) { pin_set(&P_MCUREQ, 0); }

/* ---------------------------------------------------------------- 477x frames */
static const uint8_t ESCV[256] = { [0xB0] = 3, [0x11] = 4, [0x13] = 5 };

static uint8_t crc8(const uint8_t *b, int n)
{
	uint8_t c = 0;
	while (n--) {
		c ^= *b++;
		for (int i = 0; i < 8; i++)
			c = c & 0x80 ? (uint8_t)((c << 1) ^ 0x4D) : (uint8_t)(c << 1);
	}
	return (uint8_t)((c >> 4) | (c << 4));
}

static uint8_t tx_seq, tx_rseq;

/* flags: 0x01 ack, 0x02 reliable, 0x04 rack, 0x100 control, 0x200 sync */
static int send_frame(int flags, const uint8_t *pl, int n, int ack, int rack)
{
	uint8_t body[1100], out[2300];
	int bn = 0, on = 0;
	if (n >> 8)
		flags |= 0x40;
	if (flags > 0xFF)
		flags |= 0x80;
	body[bn++] = n & 0xFF;
	body[bn++] = flags & 0xFF;
	for (int bit = 0; bit < 16; bit++) {
		int m = 1 << bit;
		if (!(flags & m))
			continue;
		body[bn++] = m == 1 ? ack : m == 2 ? tx_rseq : (m == 4 || m == 8) ? rack :
			     m == 0x40 ? n >> 8 : m == 0x80 ? flags >> 8 : 0;
	}
	memcpy(body + bn, pl, n);
	bn += n;
	uint8_t crc = crc8(body, bn);
	out[on++] = 0xB0;
	out[on++] = 0x00;
	uint8_t x = tx_seq++;
	for (int i = -1; i <= bn; i++) {
		x = i < 0 ? x : i < bn ? body[i] : crc;
		if (ESCV[x]) {
			out[on++] = 0xB0;
			out[on++] = ESCV[x];
		} else {
			out[on++] = x;
		}
	}
	out[on++] = 0xB0;
	out[on++] = 0x01;
	return ssi_write(out, on);
}

static int msg_put(uint8_t *o, int id, const uint8_t *d, int n)
{
	int k = 0;
	if (id < 0x80) o[k++] = id; else { o[k++] = 0x80 | (id >> 8); o[k++] = id & 0xFF; }
	if (n < 0x80) o[k++] = n; else { o[k++] = 0x80 | (n >> 8); o[k++] = n & 0xFF; }
	memcpy(o + k, d, n);
	return k + n;
}

/* decoder */
struct frame { int seq, flags, fields[16], crc_ok, n; uint8_t pl[1100]; };
static uint8_t dbuf[1200];
static int dlen = -1, desc;

static void on_frame(struct frame *f);

static void parse_frame(const uint8_t *b, int n)
{
	struct frame f = { 0 };
	if (n < 4)
		return;
	f.seq = b[0];
	f.crc_ok = crc8(b + 1, n - 2) == b[n - 1];
	const uint8_t *body = b + 1;
	int bn = n - 2, i = 2, len = body[0];
	f.flags = body[1];
	for (int bit = 0; bit < 16 && i < bn; bit++) {
		int m = 1 << bit;
		if (!(f.flags & m))
			continue;
		f.fields[bit] = body[i++];
		if (m == 0x40) len |= f.fields[bit] << 8;
		if (m == 0x80) f.flags |= f.fields[bit] << 8;
	}
	if (len > bn - i)
		len = bn - i;
	if (len < 0 || len > (int)sizeof f.pl)
		return;
	memcpy(f.pl, body + i, len);
	f.n = len;
	if (!f.crc_ok) {
		DBG("bad crc frame seq %d", f.seq);
		return;
	}
	on_frame(&f);
}

static void feed(const uint8_t *d, int n)
{
	for (int i = 0; i < n; i++) {
		uint8_t x = d[i];
		if (desc) {
			desc = 0;
			if (x == 0) dlen = 0;
			else if (x == 1) { if (dlen >= 0) parse_frame(dbuf, dlen); dlen = -1; }
			else if (dlen >= 0 && dlen < (int)sizeof dbuf) dbuf[dlen++] = x == 3 ? 0xB0 : x == 4 ? 0x11 : 0x13;
			continue;
		}
		if (x == 0xB0) desc = 1;
		else if (x == 0x11 || x == 0x13) ;
		else if (dlen >= 0 && dlen < (int)sizeof dbuf) dbuf[dlen++] = x;
	}
}

static uint8_t rxbuf[16384];

static int pump(void)
{
	int n = ssi_read(rxbuf, sizeof rxbuf);
	if (n > 0)
		feed(rxbuf, n);
	return n;
}

/* reliable-frame bookkeeping */
static int want_rack = -1, got_rack, sync_cnt, sync_ok, sync_b[6];
static int ver_ok;

static int send_reliable(const uint8_t *pl, int n)
{
	for (int attempt = 0; attempt < 10; attempt++) {
		uint8_t s = tx_seq, r = tx_rseq;
		want_rack = tx_rseq;
		got_rack = 0;
		send_frame(0x02, pl, n, 0, 0);
		double t0 = now();
		while (now() - t0 < 0.5 && !got_rack) {
			if (!pump())
				usleep(300);
		}
		if (got_rack) {
			tx_rseq++;
			return 0;
		}
		tx_seq = s;
		tx_rseq = r;
	}
	return -1;
}

/* ---------------------------------------------------------------- outputs */
static const char *OUT = "/run/s8-sensors";

static void put(const char *name, const char *fmt, ...)
{
	char path[128], tmp[136], buf[256];
	if (strlen(name) > 40)
		return;
	va_list ap;
	va_start(ap, fmt);
	int n = vsnprintf(buf, sizeof buf, fmt, ap);
	va_end(ap);
	snprintf(path, sizeof path, "%s/%s", OUT, name);
	snprintf(tmp, sizeof tmp, "%s.new", path);
	int fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
	if (fd < 0)
		return;
	if (write(fd, buf, n) != n) {
		close(fd);
		return;
	}
	close(fd);
	rename(tmp, path);	/* readers see whole lines; inotify gets IN_MOVED_TO */
}

/* ---------------------------------------------------------------- SSP */
#define SSP_TO_HUB 0x20
#define SSP_FROM_HUB 0x21

static uint8_t pending_write[64];
static int pending_len = -1;
static uint8_t read_reply[64];
static int read_len = -1;
static int init_done;

static void ssp_send(const uint8_t *pkt, int n)
{
	uint8_t body[300], m[310];
	body[0] = n & 0xFF;
	body[1] = n >> 8;
	memcpy(body + 2, pkt, n);
	int k = msg_put(m, SSP_TO_HUB, body, n + 2);
	send_frame(0x00, m, k, 0, 0);
}

static void ssp_instr(int cmd, int len, int opts, uint32_t data)
{
	uint8_t p[9] = { cmd, len & 0xFF, len >> 8, opts & 0xFF, opts >> 8,
			 data & 0xFF, data >> 8, data >> 16, data >> 24 };
	ssp_send(p, 9);
}

static int ssp_read(int cmd, uint8_t *out, int len)
{
	read_len = -1;
	ssp_instr(cmd, len, 0, 0);
	double t0 = now();
	while (now() - t0 < 1.0 && read_len < 0) {
		if (!pump())
			usleep(1000);
	}
	if (read_len < 0)
		return -1;
	memcpy(out, read_reply, read_len < len ? read_len : len);
	return read_len;
}

static int ssp_write(int cmd, const uint8_t *buf, int len)
{
	memcpy(pending_write, buf, len);
	pending_len = len;
	ssp_instr(cmd, len, 1, 0);
	double t0 = now();
	while (now() - t0 < 1.0 && pending_len >= 0) {
		if (!pump())
			usleep(1000);
	}
	return pending_len < 0 ? 0 : -1;
}

static int sensor_add(int type, uint32_t ms)
{
	uint8_t b[10] = { type, ms, ms >> 8, ms >> 16, ms >> 24, 0, 0, 0, 0, 0 };
	return ssp_write(0xA1, b, 10);
}

static int16_t s16(const uint8_t *p) { return (int16_t)(p[0] | p[1] << 8); }
static uint16_t u16(const uint8_t *p) { return p[0] | p[1] << 8; }
static int32_t s32(const uint8_t *p) { return (int32_t)(p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24); }

/* sample sizes measured on the dreamlte hub */
static int sample_size(int t)
{
	switch (t) {
	case 0: return 6;	/* accel 3 x s16, 4096 = 1 g */
	case 1: return 12;	/* gyro 3 x s32 */
	case 2: return 13;	/* mag uncal */
	case 3: return 6;	/* mag raw */
	case 4: return 8;	/* mag 3 x s16 + accuracy + overflow */
	case 5: return 6;	/* pressure s32 /4096 hPa, s16 temp x100 */
	case 7: return 3;	/* prox u8 + u16 */
	case 9: return 18;	/* light u32 lux, s32 cct, r g b w, a_time, a_gain */
	case 10: return 2;	/* prox raw */
	case 13: return 1;
	case 15: return 24;
	case 16: case 17: return 17;
	case 18: return 4;
	case 33: return 12;
	default: return -1;
	}
}

static unsigned stat_type[64], stat_frames, stat_dbg, stat_irq, stat_empty;
/* slow sensors (period >= 5 s): the daemon adds them, takes one sample, removes them,
 * since the hub streams e.g. the barometer at its own rate whatever delay we ask for */
static int oneshot_wait[64], oneshot_got[64];

static void on_sample(int t, const uint8_t *d)
{
	if (t < 64) {
		stat_type[t]++;
		if (oneshot_wait[t]) {	/* the first samples after power-up are off: keep the 3rd */
			if (--oneshot_wait[t])
				return;
			oneshot_got[t] = 1;
		}
	}
	switch (t) {
	case 0: {
		double x = s16(d) / 4096.0, y = s16(d + 2) / 4096.0, z = s16(d + 4) / 4096.0;
		put("accel", "%.3f %.3f %.3f\n", x, y, z);
		/* portrait = top up: device y > 0 (Android axes) */
		const char *o = NULL;
		if (y > 0.6) o = "normal";
		else if (y < -0.6) o = "inverted";
		else if (x > 0.6) o = "left";	/* rotated so the left edge is down: xrandr "left" */
		else if (x < -0.6) o = "right";
		static const char *last;
		if (o && o != last) {
			put("orientation", "%s\n", o);
			last = o;
		}
		break;
	}
	case 1: put("gyro", "%d %d %d\n", s32(d), s32(d + 4), s32(d + 8)); break;
	case 4: put("mag", "%d %d %d %d\n", s16(d), s16(d + 2), s16(d + 4), d[6]); break;
	case 5: put("pressure", "%.2f %.2f\n", s32(d) / 4096.0, s16(d + 4) / 100.0); break;
	case 7: put("proximity", "%d %d\n", d[0], u16(d + 1)); break;
	case 9: put("light", "%u %d %u %u %u %u\n", (unsigned)s32(d), s32(d + 4),
		    u16(d + 8), u16(d + 10), u16(d + 12), u16(d + 14)); break;
	case 18: put("steps", "%u\n", (unsigned)s32(d)); break;
	default: break;
	}
}

static void hub_data(const uint8_t *d, int n)
{
	int i = 0;
	while (i < n) {
		int inst = d[i++];
		if (inst == 0x37) {
			if (i >= n) return;
			int t = d[i++], sz = sample_size(t);
			if (sz < 0 || i + sz + 8 > n) { DBG("sample type %d?", t); return; }
			on_sample(t, d + i);
			i += sz + 8;
		} else if (inst == 0x03) {
			stat_dbg++;
			if (i + 2 > n) return;
			int ln = u16(d + i);
			i += 2;
			if (verbose) {
				char txt[512];
				int k = ln < 511 ? ln : 511;
				for (int j = 0; j < k && i + j < n; j++)
					txt[j] = d[i + j] >= 0x20 && d[i + j] < 0x7F ? d[i + j] : d[i + j] == '\n' ? '\n' : '.';
				txt[k] = 0;
				LOG("hub: %s", txt);
			}
			i += ln;
		} else if (inst == 0x0A) {
			init_done = 1;
		} else if (inst == 0x08) {
			i += 12;	/* gyro calibration, 3 x s32 */
		} else {
			DBG("hub inst %#x, %d bytes left", inst, n - i);
			return;
		}
	}
}

static void on_ssp(const uint8_t *b, int n)
{
	if (n < 2) return;
	int size = u16(b);
	if (size > n - 2) size = n - 2;
	b += 2;
	if (size < 4) return;
	int opts = u16(b), len = u16(b + 2);
	const uint8_t *d = b + 4;
	int dn = size - 4;
	switch (opts & 3) {
	case 0:		/* reply to READ */
		read_len = dn < len ? dn : len;
		if (read_len > (int)sizeof read_reply) read_len = sizeof read_reply;
		memcpy(read_reply, d, read_len);
		break;
	case 1:		/* hub asks for the buffer of our WRITE */
		if (pending_len >= 0) {
			ssp_send(pending_write, pending_len);
			pending_len = -1;
		}
		break;
	case 2:
		hub_data(d, dn);
		break;
	}
}

static void on_frame(struct frame *f)
{
	stat_frames++;
	if (f->flags & 0x04 && f->fields[2] == want_rack)
		got_rack = 1;
	if (f->flags & 0x02)	/* chip's reliable frame: ack it */
		send_frame(0x05, NULL, 0, f->seq, f->fields[1]);
	if (f->flags & 0x100) {
		if (f->n >= 8 && f->pl[0] == 1 && f->pl[1] == sync_cnt) {
			for (int i = 0; i < 6; i++) sync_b[i] = f->pl[2 + i];
			sync_ok = 1;
		}
		return;
	}
	int i = 0;
	while (i < f->n) {
		int id = f->pl[i++];
		if (id & 0x80) id = (id & 0x7F) << 8 | f->pl[i++];
		int ln = f->pl[i++];
		if (ln & 0x80) ln = (ln & 0x7F) << 8 | f->pl[i++];
		if (i + ln > f->n) break;
		const uint8_t *d = f->pl + i;
		if (id == 0x03 || id == 0x3B) {
			uint32_t v[5] = { 0 };
			for (int k = 0; k < 5 && k * 4 + 4 <= ln; k++) v[k] = (uint32_t)s32(d + k * 4);
			DBG("version: id %08x rom %08x", v[0], id == 0x03 ? v[1] : v[3]);
			ver_ok = v[0] == 0x004774A0 && (id == 0x03 ? v[1] : v[3]) == 0x00036A07;
		} else if (id == SSP_FROM_HUB) {
			on_ssp(d, ln);
		} else if (id == 0x19 && verbose) {
			LOG("esw: %.*s", ln > 2 ? ln - 2 : 0, d + 2);
		}
		i += ln;
	}
}

/* ---------------------------------------------------------------- patch */
static uint8_t *blob;
static int blob_len;
static uint32_t patch_addr;

static void load_patch(const char *path)
{
	FILE *f = fopen(path, "r");
	if (!f)
		DIE("%s: %s", path, strerror(errno));
	static char text[1 << 21];
	size_t n = fread(text, 1, sizeof text - 1, f);
	fclose(f);
	text[n] = 0;
	char *p = strstr(text, "<PatchAddress=");
	char *b = strstr(text, "<Blob=");
	char *l = strstr(text, "<BlobLength=");
	if (!p || !b || !l)
		DIE("%s: not a BCM patch file", path);
	patch_addr = strtoul(p + 14, NULL, 16);
	int want = atoi(l + 12);
	blob = malloc(want);
	b += 6;
	int hi = -1;
	/* hex digits until '>'; skip the C-string noise (\n" ") of the kernel header */
	for (; *b && *b != '>' && blob_len < want; b++) {
		int v;
		if (*b == '\\') { b++; continue; }
		if (*b >= '0' && *b <= '9') v = *b - '0';
		else if (*b >= 'A' && *b <= 'F') v = *b - 'A' + 10;
		else if (*b >= 'a' && *b <= 'f') v = *b - 'a' + 10;
		else continue;
		if (hi < 0) hi = v;
		else { blob[blob_len++] = hi << 4 | v; hi = -1; }
	}
	if (blob_len != want)
		DIE("%s: blob %d bytes, header says %d", path, blob_len, want);
}

static int send_sync(int cnt)
{
	uint8_t pl[2] = { 0, cnt };
	sync_cnt = cnt;
	sync_ok = 0;
	send_frame(0x300, pl, 2, 0, 0);
	double t0 = now();
	while (now() - t0 < 0.12 && !sync_ok)
		if (!pump()) usleep(500);
	return sync_ok;
}

static int do_sync(void)
{
	for (int c = 1; c <= 6; c++)
		if (send_sync(c)) {
			tx_seq = sync_b[0] + 2;
			tx_rseq = sync_b[2] + 1;
			return 0;
		}
	return -1;
}

static void hub_boot(void)
{
	static const uint8_t ab[36] = { [0 ... 35] = 0x80 };
	uint8_t m[1100], d[1000], dummy[2] = { 0x20, 0 }, rx[2];

	field(P_MISO.bank + 8, P_MISO.idx * 2, 2, 3);	/* MISO pull-up: an idle line reads ff */
	pin_cfg(&P_MCURESP, 0, 3);
	pin_set(&P_MCUREQ, 0); pin_cfg(&P_MCUREQ, 1, 0);
	pin_set(&P_PWR_EN, 1); pin_cfg(&P_PWR_EN, 1, 0);
	pin_set(&P_NSTDBY, 0); pin_cfg(&P_NSTDBY, 1, 0);
	ldo38_saved = pmic_rw(L38CTRL, -1);
	if (ldo38_saved < 0)
		DIE("read LDO38");
	pmic_rw(L38CTRL, (ldo38_saved & 0x3F) | 0xC0);
	msleep(50);
	pin_set(&P_NSTDBY, 1);
	msleep(300);
	spi_xfer(dummy, rx, 2);		/* the first transaction wakes the SSI */

	int synced = 0;
	for (int a = 0; a < 5 && !synced; a++) {
		ssi_write(ab, sizeof ab);
		msleep(100);
		tx_seq = 0;
		synced = !do_sync();
	}
	if (!synced)
		DIE("hub ROM: no sync after AutoBaud");

	/* version */
	ver_ok = 0;
	int k = msg_put(m, 0x00, NULL, 0);
	if (send_reliable(m, k))
		DIE("get-version: no ack");
	double t0 = now();
	while (now() - t0 < 0.5 && !ver_ok)
		if (!pump()) usleep(500);
	if (!ver_ok)
		DIE("hub ROM: unexpected version (want 4774A0 / rom 36A07)");

	/* patch records: F1 = memory write -> msg 0x05, F4 = call -> msg 0x37 */
	double t1 = now();
	int nrec = 0;
	for (int i = 0; i < blob_len;) {
		int ty = blob[i], ln = blob[i + 1] | blob[i + 2] << 8;
		const uint8_t *body = blob + i + 3;
		i += 3 + ln;
		if (ty == 0xF1) {
			uint32_t addr; memcpy(&addr, body, 4);
			int dn = ln - 4;
			memcpy(d, &addr, 4); d[4] = dn & 0xFF; d[5] = dn >> 8;
			memcpy(d + 6, body + 4, dn);
			k = msg_put(m, 0x05, d, dn + 6);
		} else if (ty == 0xF4) {
			memset(d, 0, 20);
			memcpy(d, body, ln < 20 ? ln : 20);
			k = msg_put(m, 0x37, d, 20);
		} else {
			DIE("patch record type %#x not handled", ty);
		}
		if (send_reliable(m, k))
			DIE("patch record %d: no ack", nrec);
		nrec++;
	}
	uint32_t go[5] = { patch_addr, 0, 0, 0, 0 };
	k = msg_put(m, 0x37, (uint8_t *)go, 20);
	send_frame(0x00, m, k, 0, 0);
	LOG("patch: %d records in %.1f s, started at %#x", nrec, now() - t1, patch_addr);

	/* ESW comes up with a fresh transport: sync again, then what lhd sends */
	t0 = now();
	while (now() - t0 < 1.5)
		if (!pump()) usleep(2000);
	if (do_sync())
		DIE("ESW: no sync");
	uint8_t hc[6] = { 1, 0, 0xFF, 0xDF, 0xFF, 0xFE };
	k = msg_put(m, 0x2B, hc, 6);
	send_frame(0x00, m, k, 0, 0);
	uint8_t s34[2] = { 0x11, 0x01 };
	k = msg_put(m, 0x34, s34, 2);
	if (send_reliable(m, k))
		LOG("msg 0x34: no ack");
}

/* ---------------------------------------------------------------- main */
static volatile sig_atomic_t stop;
static void on_sig(int s) { (void)s; stop = 1; }

static int powered;

static void cleanup(void)
{
	if (memfd >= 0) {
		if (powered)
			pins_restore();
		powered = 0;
	}
	if (pmic_fd >= 0 && ldo38_saved >= 0) {
		pmic_rw(L38CTRL, ldo38_saved);
		ldo38_saved = -1;
	}
}

int main(int argc, char **argv)
{
	const char *patch = "/lib/firmware/s8/bcm4774_dream_patch.txt";
	int want[64][2], nwant = 0;

	for (int i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "-v")) verbose = 1;
		else if (!strcmp(argv[i], "-p") && i + 1 < argc) patch = argv[++i];
		else if (!strcmp(argv[i], "-s") && i + 1 < argc && nwant < 64) {
			if (sscanf(argv[++i], "%d:%d", &want[nwant][0], &want[nwant][1]) == 2) nwant++;
		} else {
			fprintf(stderr, "usage: %s [-v] [-p patch] [-s type:ms ...]\n", argv[0]);
			return 2;
		}
	}
	if (!nwant) {
		static const int def[][2] = { { 0, 200 }, { 9, 1000 }, { 7, 1000 }, { 5, 60000 } };
		memcpy(want, def, sizeof def);
		nwant = 4;
	}

	struct sigaction sa = { .sa_handler = on_sig };	/* no SA_RESTART: poll() returns EINTR */
	sigaction(SIGTERM, &sa, NULL);
	sigaction(SIGINT, &sa, NULL);
	mkdir(OUT, 0755);
	load_patch(patch);
	memfd = open("/dev/mem", O_RDWR | O_SYNC | O_CLOEXEC);
	if (memfd < 0)
		DIE("/dev/mem: %s", strerror(errno));
	pmic_open();
	spi_open();
	pins_save();
	powered = 1;
	hub_boot();
	hostreq_open();
	pin_set(&P_MCUREQ, 1);		/* keep the hub awake during init */

	/* SSP init as Samsung's initialize_mcu */
	uint8_t r[8] = { 0 };
	if (ssp_read(0x0F, r, 1) != 1 || r[0] != 0x55)
		DIE("hub WHOAMI: %#x (want 0x55)", r[0]);
	uint64_t avail = 0;
	ssp_read(0xF4, (uint8_t *)&avail, 8);
	ssp_read(0xF0, r, 4);
	LOG("hub up: sensors %#llx, firmware %u", (unsigned long long)avail, (unsigned)s32(r));
	put("available", "%#llx\n", (unsigned long long)avail);
	uint8_t form[3] = { 0, 0, 6 };	/* DT: acc-position 0, mag-position 6 */
	ssp_write(0xF1, form, 3);
	/* the ESW starts accel/gyro by itself (Add_First 0, 1): take them back */
	for (int t = 0; t < 2; t++) {
		uint8_t b[10] = { t };
		ssp_write(0xA2, b, 10);
	}
	double due[64] = { 0 };
	for (int i = 0; i < nwant; i++) {
		if (!(avail >> want[i][0] & 1)) {
			LOG("sensor %d not on this hub", want[i][0]);
			want[i][0] = -1;
			continue;
		}
		if (want[i][1] >= 5000)
			due[i] = now();		/* polled below */
		else if (sensor_add(want[i][0], want[i][1]))
			LOG("sensor %d: add failed", want[i][0]);
	}
	bye();
	put("state", "running\n");

	/* event loop: sleep until host_req rises */
	struct pollfd pfd = { .fd = hostreq_fd, .events = POLLIN };
	while (!stop) {
		double t = now(), next = t + 60;
		for (int i = 0; i < nwant; i++) {
			int ty = want[i][0];
			if (ty < 0 || want[i][1] < 5000)
				continue;
			if (oneshot_got[ty]) {		/* sample arrived: switch it off again */
				uint8_t b[10] = { ty };
				oneshot_got[ty] = 0;
				hello(); ssp_write(0xA2, b, 10); bye();
			}
			if (due[i] && t >= due[i]) {
				hello(); sensor_add(ty, 200); bye();
				oneshot_wait[ty] = 3;
				due[i] = t + want[i][1] / 1000.0;
			}
			if (due[i] && due[i] < next)
				next = due[i];
		}
		if (!hostreq_level()) {
			int ms = (int)((next - now()) * 1000);
			int pr = poll(&pfd, 1, ms < 0 ? 0 : ms);
			if (pr < 0 && errno == EINTR)
				continue;
		}
		hostreq_drain();
		stat_irq++;
		hello();
		int got = 0;
		for (int i = 0; i < 8; i++) {
			int n = pump();
			got += n;
			if (!n && !hostreq_level())
				break;
		}
		if (!got) stat_empty++;
		bye();
		static double tstat;
		if (verbose && now() - tstat > 10) {
			char b[512] = ""; int k = 0;
			for (int t = 0; t < 64; t++)
				if (stat_type[t]) k += snprintf(b + k, sizeof b - k, " %d:%u", t, stat_type[t]);
			LOG("10 s: irq %u (empty %u) frames %u dbg %u samples%s", stat_irq, stat_empty, stat_frames, stat_dbg, b);
			memset(stat_type, 0, sizeof stat_type);
			stat_irq = stat_empty = stat_frames = stat_dbg = 0;
			tstat = now();
		}
	}

	for (int i = 0; i < nwant; i++) {
		uint8_t b[10] = { want[i][0] };
		ssp_write(0xA2, b, 10);
	}
	put("state", "stopped\n");
	cleanup();
	return 0;
}
