// SPDX-License-Identifier: GPL-2.0-only
/* Enable runtime PM once, only on the verified idle DWC3 and captive hubs. */
#define pr_fmt(fmt) KBUILD_MODNAME ": " fmt
#include <linux/module.h>
#include <linux/platform_device.h>
#include <linux/of_platform.h>
#include <linux/pm_domain.h>
#include <linux/pm_runtime.h>
#include <linux/netdevice.h>
#include <linux/usb.h>
#include <linux/workqueue.h>
#include <net/net_namespace.h>

static bool pilot;
module_param(pilot, bool, 0444);
static bool enabled = true;
module_param(enabled, bool, 0444);
static bool applied;
module_param(applied, bool, 0444);

enum port { LAN, XHCI, PHY, CORE, WRAPPER, COUNT };
struct chain {
	struct device *dev[COUNT];
	unsigned int seen;
};
static struct chain owned;
static unsigned int attempts;
static struct device_node *controller;

static const struct of_device_id matches[] = {
	{ .compatible = "qcom,sm6225-usb-runtime-pm" }, {}
};
MODULE_DEVICE_TABLE(of, matches);
/* Older firmware has no PM policy node. Match the built-in NCM function
 * for the opt-in pilot only. Never register a competing USB driver.
 */
static const struct usb_device_id network[] = {
	{ USB_DEVICE_AND_INTERFACE_INFO(0x0b95, 0x1790, 2, 13, 0) }, {}
};
MODULE_DEVICE_TABLE(usb, network);

static int scan(struct usb_device *u, void *arg)
{
	struct chain *c = arg;
	struct device *host = u->bus->controller;
	unsigned int vid = le16_to_cpu(u->descriptor.idVendor);
	unsigned int pid = le16_to_cpu(u->descriptor.idProduct);
	unsigned int bit;

	if (!host || !host->parent || host->parent->of_node != controller)
		return -ENODEV;
	if (!u->parent && vid == 0x1d6b && (pid == 2 || pid == 3))
		bit = pid == 2 ? BIT(0) : BIT(1);
	else if (u->level == 1 && u->portnum == 1 && vid == 0x0424 && pid == 0x2514)
		bit = BIT(2);
	else if (u->level == 2 && u->portnum == 1 && vid == 0x0b95 && pid == 0x1790)
		bit = BIT(3);
	else if (u->level == 2 && u->portnum == 2 && vid == 0x05e3 && pid == 0x0610)
		bit = BIT(4);
	else
		return -EBUSY;

	if (c->seen & bit)
		return -EBUSY;
	if (bit == BIT(3)) {
		c->dev[LAN] = get_device(&u->dev);
		c->dev[XHCI] = get_device(host);
	}
	c->seen |= bit;
	return 0;
}

static bool quiet(struct device *adapter)
{
	struct usb_device *u = to_usb_device(adapter);
	struct net_device *net;
	struct usb_interface *intf;
	bool ok = false;
	int i;

	usb_lock_device(u);
	if (u->state != USB_STATE_CONFIGURED || !u->actconfig ||
	    u->actconfig->desc.bNumInterfaces != 2)
		goto out;
	for (i = 0; i < 2; ++i) {
		intf = u->actconfig->interface[i];
		if (!intf || !device_trylock(&intf->dev))
			goto out;
		ok = intf->dev.driver && !strcmp(intf->dev.driver->name, "cdc_ncm") &&
		     to_usb_driver(intf->dev.driver)->supports_autosuspend;
		device_unlock(&intf->dev);
		if (!ok)
			goto out;
		ok = false;
	}
	/* The USB lock pins both interfaces. Never pick a NIC by its name. */
	rcu_read_lock();
	for_each_netdev_rcu(&init_net, net) {
		if (net->dev.parent != &u->actconfig->interface[0]->dev &&
		    net->dev.parent != &u->actconfig->interface[1]->dev)
			continue;
		if (ok || net->reg_state != NETREG_REGISTERED ||
		    netif_carrier_ok(net) || !netif_running(net)) {
			ok = false;
			break;
		}
		ok = true;
	}
	rcu_read_unlock();
out:
	usb_unlock_device(u);
	return ok;
}

static bool automatic(struct device *dev)
{
	unsigned long flags;
	bool result;

	spin_lock_irqsave(&dev->power.lock, flags);
	result = dev->power.runtime_auto;
	spin_unlock_irqrestore(&dev->power.lock, flags);
	return result;
}

static bool retained(struct device *d)
{
	struct generic_pm_domain *pd;
	bool ok = false;

	if (!device_trylock(d))
		return false;
	if (d->driver && !strcmp(d->driver->name, "dwc3-qcom-legacy") &&
	    d->pm_domain && dev_pm_genpd_is_on(d)) {
		pd = pd_to_genpd(d->pm_domain);
		ok = !strcmp(pd->name, "gcc_usb30_prim") &&
		     (pd->flags & GENPD_FLAG_RPM_ALWAYS_ON);
	}
	device_unlock(d);
	return ok;
}

static void release_chain(struct chain *c, int changed)
{
	int i;

	while (changed > 0) {
		struct device *d = c->dev[--changed];

		if (device_is_registered(d) && automatic(d))
			pm_runtime_forbid(d);
	}
	for (i = 0; i < COUNT; ++i)
		put_device(c->dev[i]);
}

static bool setup(void)
{
	struct chain c = {};
	struct platform_device *phy;
	struct device_node *np;
	struct device **dev = c.dev;
	int i, changed = 0;

	if (usb_for_each_dev(&c, scan) || c.seen != GENMASK(4, 0))
		goto skip;
	dev[CORE] = get_device(dev[XHCI]->parent);
	dev[WRAPPER] = get_device(dev[CORE]->parent);
	np = of_parse_phandle(controller, "phys", 0);
	phy = np ? of_find_device_by_node(np) : NULL;
	of_node_put(np);
	if (!phy)
		goto skip;
	dev[PHY] = &phy->dev;
	if (!dev[WRAPPER] || !of_device_is_compatible(phy->dev.of_node, "qcom,sm6225-usb-hs-phy") ||
	    !of_property_read_bool(controller, "xhci-skip-phy-init-quirk") ||
	    !of_property_read_bool(dev[WRAPPER]->of_node, "wakeup-source") ||
	    !device_may_wakeup(dev[CORE]) || !device_may_wakeup(dev[WRAPPER]) ||
	    !device_may_wakeup(dev[XHCI]) || !retained(dev[WRAPPER]))
		goto skip;

	for (i = 0; i < COUNT; ++i)
		if (!device_is_registered(dev[i]) || !pm_runtime_enabled(dev[i]) ||
		    !device_is_bound(dev[i]) || automatic(dev[i]))
			goto skip;
	for (i = 0; i < COUNT; ++i) {
		if (!quiet(dev[LAN]) || !device_is_registered(dev[i]) ||
		    !retained(dev[WRAPPER]) || automatic(dev[i]))
			goto skip;
		pm_runtime_allow(dev[i]);
		changed++;
		if (!automatic(dev[i]))
			goto skip;
	}
	if (!retained(dev[WRAPPER]))
		goto skip;
	owned = c;
	applied = true;
	pr_info("idle allowed on %s, PHY, DWC3 and NCM with domain retained\n",
		dev_name(dev[XHCI]));
	return true;
skip:
	release_chain(&c, changed);
	return false;
}

static void probe_idle(struct work_struct *work);
static DECLARE_DELAYED_WORK(idle_work, probe_idle);
static void probe_idle(struct work_struct *work)
{
	if (setup())
		return;
	if (++attempts < 60)
		queue_delayed_work(system_freezable_wq, &idle_work, 2 * HZ);
	else
		pr_info("no matching idle topology, leaving existing policy unchanged\n");
}

static int __init sm6225_usb_init(void)
{
	struct device_node *np;

	if (!enabled || !of_machine_is_compatible("qcom,sm6225-qcm4325"))
		return -ENODEV;
	np = of_find_matching_node(NULL, matches);
	if (np && of_device_is_available(np))
		controller = of_parse_phandle(np, "qcom,controller", 0);
	else if (!np && pilot)
		controller = of_find_node_by_path("/soc@0/usb@4ef8800/usb@4e00000");
	of_node_put(np);
	if (!controller || !of_device_is_compatible(controller, "snps,dwc3")) {
		of_node_put(controller);
		return -ENODEV;
	}
	queue_delayed_work(system_freezable_wq, &idle_work, 8 * HZ);
	return 0;
}

static void __exit sm6225_usb_exit(void)
{
	cancel_delayed_work_sync(&idle_work);
	if (applied)
		release_chain(&owned, COUNT);
	of_node_put(controller);
}
module_init(sm6225_usb_init);
module_exit(sm6225_usb_exit);
MODULE_LICENSE("GPL");
MODULE_VERSION("1.1");
MODULE_DESCRIPTION("SM6225 DWC3 runtime PM with retained USB domain");
