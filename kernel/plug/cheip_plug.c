// SPDX-License-Identifier: GPL-2.0
/*
 * The USB cable going in or out wakes the phone (Lumia, PM8226 charger).
 *
 * qcom_smbb arms none of its interrupts for wakeup, so a cable plugged in
 * during suspend-to-idle goes unseen until something else wakes the phone:
 * no charge notice and, the charger being the USB extcon on the Lumias, no
 * USB link. While this module is loaded chg-gone and usb-valid wake it.
 * Both: on the 636 usb-valid fired twice in 6.7 hours of plugging (19/12),
 * chg-gone on every plug. kernel/0019 does the same in the driver; with
 * both, the interrupts are only armed twice.
 *
 * Both or none: if one is missing it does not load. cheip-sleep loads it.
 * Unloading puts everything back. State: /sys/kernel/irq/N/wakeup
 */
#include <linux/interrupt.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/of_irq.h>

static const char * const names[] = { "chg-gone", "usb-valid" };
static int irqs[ARRAY_SIZE(names)];

static void undo(int n)
{
	while (n--)
		disable_irq_wake(irqs[n]);
}

static int __init cheip_plug_init(void)
{
	struct device_node *np = of_find_compatible_node(NULL, NULL, "qcom,pm8226-charger");
	int i, ret = 0;

	if (!np || !of_device_is_available(np)) {
		of_node_put(np);
		pr_err("cheip_plug: no PM8226 charger\n");
		return -ENODEV;
	}
	for (i = 0; i < ARRAY_SIZE(names); i++) {
		irqs[i] = of_irq_get_byname(np, names[i]);
		ret = irqs[i] > 0 ? enable_irq_wake(irqs[i]) : (irqs[i] ? irqs[i] : -ENODEV);
		if (ret) {
			pr_err("cheip_plug: %s cannot wake the phone (irq %d): %d\n", names[i], irqs[i], ret);
			undo(i);
			break;
		}
	}
	of_node_put(np);
	if (ret)
		return ret;
	pr_info("cheip_plug: the cable wakes the phone (chg-gone %d, usb-valid %d)\n", irqs[0], irqs[1]);
	return 0;
}

static void __exit cheip_plug_exit(void)
{
	undo(ARRAY_SIZE(names));
	pr_info("cheip_plug: off\n");
}

module_init(cheip_plug_init);
module_exit(cheip_plug_exit);
MODULE_DESCRIPTION("The USB cable wakes the phone from suspend-to-idle (Lumia PM8226)");
MODULE_LICENSE("GPL");
