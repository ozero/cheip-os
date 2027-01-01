// SPDX-License-Identifier: GPL-2.0
/*
 * s8_dvfs: set the Exynos8895 memory (MIF) and bus (INT) DVFS levels through
 * the ACPM firmware, by hand, for measurements. Nothing in mainline asks for
 * them, so they stay where the bootloader left them (MIF 1794 MHz, INT 667 MHz).
 *
 *   echo 421000 > /sys/module/s8_dvfs/parameters/mif_khz
 *   echo 178000 > /sys/module/s8_dvfs/parameters/int_khz
 *
 * The ACPM firmware picks the level; a reboot restores the bootloader's.
 */
#include <linux/clk.h>
#include <linux/clk-provider.h>
#include <linux/module.h>
#include <linux/of.h>

static struct clk *clks[8];   /* EXYNOS8895_CLK_ACPM_DVFS_*: 0 MIF, 1 INT, 7 DISP */
static unsigned int mif_khz, int_khz, disp_khz;

static int set_khz(const char *val, const struct kernel_param *kp)
{
	int idx = kp->arg == &mif_khz ? 0 : kp->arg == &int_khz ? 1 : 7;
	unsigned int khz;
	int ret = kstrtouint(val, 0, &khz);

	if (ret)
		return ret;
	if (IS_ERR_OR_NULL(clks[idx]))
		return -ENODEV;
	if (idx == 0 && khz > 1794000)
		return -EINVAL;   /* 2093 MHz (overclock level) hangs the phone */
	ret = clk_set_rate(clks[idx], (unsigned long)khz * 1000);
	pr_info("s8_dvfs: %s -> %u kHz: %d\n", idx == 0 ? "mif" : idx == 1 ? "int" : "disp", khz, ret);
	if (!ret)
		*(unsigned int *)kp->arg = khz;
	return ret;
}

static const struct kernel_param_ops khz_ops = {
	.set = set_khz,
	.get = param_get_uint,
};
module_param_cb(mif_khz, &khz_ops, &mif_khz, 0644);
module_param_cb(int_khz, &khz_ops, &int_khz, 0644);
module_param_cb(disp_khz, &khz_ops, &disp_khz, 0644);

static int __init s8_dvfs_init(void)
{
	struct device_node *np = of_find_compatible_node(NULL, NULL, "samsung,exynos8895-acpm-ipc");
	int i;

	if (!np)
		return -ENODEV;
	for (i = 0; i < 8; i++) {
		if (i > 1 && i != 7)
			continue;
		struct of_phandle_args args = { .np = np, .args_count = 1, .args = { i } };

		clks[i] = of_clk_get_from_provider(&args);
		if (IS_ERR(clks[i])) {
			pr_err("s8_dvfs: clock %d: %ld\n", i, PTR_ERR(clks[i]));
			of_node_put(np);
			return PTR_ERR(clks[i]);
		}
	}
	of_node_put(np);
	pr_info("s8_dvfs: MIF and INT through ACPM\n");
	return 0;
}

static void __exit s8_dvfs_exit(void)
{
	clk_put(clks[0]);
	clk_put(clks[1]);
	clk_put(clks[7]);
}

module_init(s8_dvfs_init);
module_exit(s8_dvfs_exit);
MODULE_DESCRIPTION("Exynos8895 MIF/INT DVFS by hand (ACPM)");
MODULE_LICENSE("GPL");
