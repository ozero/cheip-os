// SPDX-License-Identifier: GPL-2.0
/*
 * Lets the modem wake the phone (Lumia, MSM8x26).
 *
 * The mainline drivers leave the modem's interrupts out of suspend-to-idle:
 * a call or a packet does not end it. Worse, the two interrupts of bam-dmux
 * (mobile data) sit below the smsm one, and one that comes while they are
 * suspended is dropped (irq_sw_resend() finds no parent to send it again).
 * bam-dmux turns its state around at each one, so from then on it is out of
 * step with the modem and no data passes, without an error.
 *
 * While this module is loaded:
 *   wakes the phone: smsm (data), the modem's smd-edge (its control channel),
 *                    smp2p and the watchdog (the modem crashed)
 *   never suspended: "pc" and "pc-ack" of bam-dmux
 *
 * All of them or none: if one is missing it does not load. cheip-sleep loads
 * it, and keeps the phone awake if it cannot. Unloading puts everything back.
 * State: /sys/kernel/irq/N/wakeup
 */
#include <linux/interrupt.h>
#include <linux/irq.h>
#include <linux/irqdesc.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/of_irq.h>

#define MODEM 1 /* the modem's number in smsm (reg) and smp2p (remote-pid) */

enum { SMSM, SMD, SMP2P, WDOG, NWAKE };
enum { PC, PC_ACK, NKEEP };

static const char * const wake_name[NWAKE] = { "smsm", "smd-edge", "smp2p", "wdog" };
static int wake[NWAKE];
static int keep[NKEEP];

/* What IRQF_NO_SUSPEND does when an interrupt is requested */
static int no_suspend(int irq, int by)
{
	struct irq_data *d = irq_get_irq_data(irq);
	struct irq_desc *desc = d ? irq_data_to_desc(d) : NULL;
	unsigned long flags;

	if (!desc)
		return -EINVAL;
	raw_spin_lock_irqsave(&desc->lock, flags);
	desc->no_suspend_depth += by;
	raw_spin_unlock_irqrestore(&desc->lock, flags);
	return 0;
}

static int smsm_irq(void)
{
	struct device_node *smsm = of_find_compatible_node(NULL, NULL, "qcom,smsm");
	struct device_node *np;
	int irq = 0;
	u32 reg;

	for_each_child_of_node(smsm, np)
		if (!of_property_read_u32(np, "reg", &reg) && reg == MODEM)
			irq = of_irq_get(np, 0);
	of_node_put(smsm);
	return irq;
}

static int smp2p_irq(void)
{
	struct device_node *np;
	int irq = 0;
	u32 pid;

	for_each_compatible_node(np, NULL, "qcom,smp2p")
		if (!of_property_read_u32(np, "qcom,remote-pid", &pid) && pid == MODEM)
			irq = of_irq_get(np, 0);
	return irq;
}

static void find(void)
{
	struct device_node *dmux = of_find_compatible_node(NULL, NULL, "qcom,bam-dmux");
	struct device_node *modem = of_get_parent(dmux);
	struct device_node *edge = of_get_child_by_name(modem, "smd-edge");

	wake[SMSM] = smsm_irq();
	wake[SMP2P] = smp2p_irq();
	if (modem)
		wake[WDOG] = of_irq_get_byname(modem, "wdog");
	if (edge)
		wake[SMD] = of_irq_get(edge, 0);
	if (dmux) {
		keep[PC] = of_irq_get_byname(dmux, "pc");
		keep[PC_ACK] = of_irq_get_byname(dmux, "pc-ack");
	}
	of_node_put(edge);
	of_node_put(modem);
	of_node_put(dmux);
}

static void undo(int nwake, int nkeep)
{
	while (nkeep--)
		no_suspend(keep[nkeep], -1);
	while (nwake--)
		disable_irq_wake(wake[nwake]);
}

static int __init cheip_wake_init(void)
{
	int i, ret;

	find();
	for (i = 0; i < NWAKE; i++) {
		ret = wake[i] > 0 ? enable_irq_wake(wake[i]) : -ENODEV;
		if (ret) {
			pr_err("cheip_wake: %s cannot wake the phone (irq %d): %d\n", wake_name[i], wake[i], ret);
			undo(i, 0);
			return ret;
		}
	}
	for (i = 0; i < NKEEP; i++) {
		ret = keep[i] > 0 ? no_suspend(keep[i], 1) : -ENODEV;
		if (ret) {
			pr_err("cheip_wake: no bam-dmux interrupt (irq %d): %d\n", keep[i], ret);
			undo(NWAKE, i);
			return ret;
		}
	}
	pr_info("cheip_wake: the modem wakes the phone (irqs %d %d %d %d, always on %d %d)\n",
		wake[SMSM], wake[SMD], wake[SMP2P], wake[WDOG], keep[PC], keep[PC_ACK]);
	return 0;
}

static void __exit cheip_wake_exit(void)
{
	undo(NWAKE, NKEEP);
	pr_info("cheip_wake: off\n");
}

module_init(cheip_wake_init);
module_exit(cheip_wake_exit);
MODULE_DESCRIPTION("The modem wakes the phone from suspend-to-idle (Lumia MSM8x26)");
MODULE_LICENSE("GPL");
