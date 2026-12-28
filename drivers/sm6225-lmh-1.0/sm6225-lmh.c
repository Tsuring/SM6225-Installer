// SPDX-License-Identifier: GPL-2.0-only
/* One level interrupt reports hardware frequency limits for both CPU domains. */
#include <linux/arch_topology.h>
#include <linux/cpufreq.h>
#include <linux/delay.h>
#include <linux/interrupt.h>
#include <linux/io.h>
#include <linux/irq.h>
#include <linux/jiffies.h>
#include <linux/module.h>
#include <linux/of_address.h>
#include <linux/platform_device.h>
#include <linux/pm.h>
#include "sm6225-lmh.h"

struct sm6225_lmh {
	struct sm6225_lmh_table tables[SM6225_LMH_DOMAINS];
	cpumask_t cpus[SM6225_LMH_DOMAINS];
	void __iomem *vote[SM6225_LMH_DOMAINS];
	void __iomem *clear;
	atomic64_t events, samples, acks;
	unsigned long last_ack;
	unsigned int rapid;
	unsigned int cap[SM6225_LMH_DOMAINS];
	bool stopping;
	int irq;
};

static void report_cap(struct sm6225_lmh *lmh, unsigned int i, unsigned int khz)
{
	if (lmh->cap[i] == khz)
		return;
	topology_update_hw_pressure(&lmh->cpus[i], khz);
	WRITE_ONCE(lmh->cap[i], khz);
}

static unsigned int read_limits(struct sm6225_lmh *lmh, unsigned int *votes,
				unsigned int *limits)
{
	unsigned int i;

	for (i = 0; i < SM6225_LMH_DOMAINS; i++)
		votes[i] = readl_relaxed(lmh->vote[i]) & 0x3ff;
	return sm6225_lmh_sample(lmh->tables, votes, limits);
}

static ssize_t limits_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct sm6225_lmh *lmh = dev_get_drvdata(dev);
	unsigned int votes[2], limits[2], mask;

	if (READ_ONCE(lmh->stopping))
		return -EAGAIN;
	mask = read_limits(lmh, votes, limits);
	return sysfs_emit(buf, "irq=%d vote0=%u vote4=%u khz0=%u khz4=%u mask=%u "
			  "reported0=%u reported4=%u events=%lld samples=%lld acks=%lld rapid=%u\n",
			  lmh->irq, votes[0], votes[1], limits[0], limits[1], mask,
			  READ_ONCE(lmh->cap[0]), READ_ONCE(lmh->cap[1]),
			  atomic64_read(&lmh->events), atomic64_read(&lmh->samples),
			  atomic64_read(&lmh->acks), READ_ONCE(lmh->rapid));
}
static DEVICE_ATTR_RO(limits);

static struct attribute *lmh_attrs[] = { &dev_attr_limits.attr, NULL };
ATTRIBUTE_GROUPS(lmh);

static irqreturn_t lmh_thread(int irq, void *ptr)
{
	struct sm6225_lmh *lmh = ptr;
	unsigned int votes[2], limits[2], mask, i, count = 0;

	/* IRQF_ONESHOT masks the shared line through the last acknowledgement. */
	atomic64_inc(&lmh->events);
	if (atomic64_read(&lmh->acks) &&
	    time_before(jiffies, lmh->last_ack + msecs_to_jiffies(10)))
		WRITE_ONCE(lmh->rapid, min(lmh->rapid + 1, 8U));
	else
		WRITE_ONCE(lmh->rapid, 0);
	while (!READ_ONCE(lmh->stopping)) {
		mask = read_limits(lmh, votes, limits);
		atomic64_inc(&lmh->samples);
		for (i = 0; i < SM6225_LMH_DOMAINS; i++)
			report_cap(lmh, i, limits[i]);
		if (!mask && count) {
			lmh->last_ack = jiffies;
			writel(0xff, lmh->clear);
			atomic64_inc(&lmh->acks);
			break;
		}
		/* Recheck even an empty first sample. Bound sustained polling. */
		if (count < 64) {
			count++;
			if (!mask && lmh->rapid == 8)
				usleep_range(50000, 52000);
			else
				usleep_range(SM6225_LMH_DELAY_MS * 1000, 4000);
		} else {
			usleep_range(20000, 22000);
		}
	}
	return IRQ_HANDLED;
}

static int setup_domain(struct device *dev, struct device_node *hw,
			struct sm6225_lmh *lmh, unsigned int id)
{
	struct sm6225_lmh_table *table = &lmh->tables[id];
	struct cpufreq_frequency_table *entry;
	struct cpufreq_policy *policy;
	struct resource res;
	unsigned int cpu = id ? 4 : 0;
	int ret = 0;

	if (of_address_to_resource(hw, id, &res) || res.start != 0xf521000 + id * 0x2000 ||
	    resource_size(&res) != 0x1000)
		return -EINVAL;
	policy = cpufreq_cpu_get(cpu);
	if (!policy)
		return -EPROBE_DEFER;
	if (!policy->freq_table || cpumask_first(policy->related_cpus) != cpu) {
		ret = -EINVAL;
		goto put;
	}
	cpumask_copy(&lmh->cpus[id], policy->related_cpus);
	cpufreq_for_each_valid_entry(entry, policy->freq_table) {
		if (!entry->frequency || table->count == SM6225_LMH_OPPS) {
			ret = -EINVAL;
			goto put;
		}
		table->khz[table->count++] = entry->frequency;
		table->maximum = max(table->maximum, entry->frequency);
	}
	if (!table->count || table->maximum != policy->cpuinfo.max_freq ||
	    table->maximum != (id ? 2400000 : 1900800)) {
		ret = -EINVAL;
		goto put;
	}
	lmh->cap[id] = table->maximum;
	/* The cpufreq driver owns this range. Only read the current vote. */
	lmh->vote[id] = devm_ioremap(dev, res.start + 0x704, 4);
	if (!lmh->vote[id])
		ret = -ENOMEM;
put:
	cpufreq_cpu_put(policy);
	return ret;
}

static int lmh_probe(struct platform_device *pdev)
{
	struct device *dev = &pdev->dev;
	struct device_node *hw;
	struct sm6225_lmh *lmh;
	struct resource *res;
	int i, ret;

	if (!of_machine_is_compatible("qcom,sm6225-qcm4325") ||
	    !dev->of_node || !of_device_is_compatible(dev->of_node, "qcom,sm6225-lmh-shared") ||
	    !of_device_is_available(dev->of_node))
		return -ENODEV;
	res = platform_get_resource(pdev, IORESOURCE_MEM, 0);
	if (!res || res->start != 0xf550808 || resource_size(res) != 4)
		return -EINVAL;
	lmh = devm_kzalloc(dev, sizeof(*lmh), GFP_KERNEL);
	if (!lmh)
		return -ENOMEM;
	lmh->irq = platform_get_irq(pdev, 0);
	if (lmh->irq < 0)
		return lmh->irq;
	if (!irq_get_irq_data(lmh->irq) ||
	    irqd_to_hwirq(irq_get_irq_data(lmh->irq)) != 69 ||
	    irq_get_trigger_type(lmh->irq) != IRQ_TYPE_LEVEL_HIGH)
		return -EINVAL;
	hw = of_parse_phandle(dev->of_node, "qcom,cpufreq-hw", 0);
	if (!hw)
		return -EINVAL;
	if (!of_device_is_compatible(hw, "qcom,cpufreq-hw") ||
	    of_property_present(hw, "interrupts") || of_property_present(hw, "interrupts-extended")) {
		of_node_put(hw);
		return -EINVAL;
	}
	for (i = 0; i < SM6225_LMH_DOMAINS; i++) {
		ret = setup_domain(dev, hw, lmh, i);
		if (ret)
			break;
	}
	of_node_put(hw);
	if (ret)
		return ret;
	if (cpumask_intersects(&lmh->cpus[0], &lmh->cpus[1]))
		return -EINVAL;
	lmh->clear = devm_ioremap_resource(dev, res);
	if (IS_ERR(lmh->clear))
		return PTR_ERR(lmh->clear);
	platform_set_drvdata(pdev, lmh);
	return devm_request_threaded_irq(dev, lmh->irq, NULL, lmh_thread,
					 IRQF_ONESHOT, dev_name(dev), lmh);
}

static int lmh_suspend(struct device *dev)
{
	struct sm6225_lmh *lmh = dev_get_drvdata(dev);
	int i;

	WRITE_ONCE(lmh->stopping, true);
	disable_irq(lmh->irq);
	for (i = 0; i < SM6225_LMH_DOMAINS; i++)
		report_cap(lmh, i, lmh->tables[i].maximum);
	return 0;
}

static int lmh_resume(struct device *dev)
{
	struct sm6225_lmh *lmh = dev_get_drvdata(dev);

	WRITE_ONCE(lmh->stopping, false);
	enable_irq(lmh->irq);
	return 0;
}
static DEFINE_SIMPLE_DEV_PM_OPS(lmh_pm, lmh_suspend, lmh_resume);

static void lmh_remove(struct platform_device *pdev)
{
	struct sm6225_lmh *lmh = platform_get_drvdata(pdev);
	int i;

	WRITE_ONCE(lmh->stopping, true);
	devm_free_irq(&pdev->dev, lmh->irq, lmh);
	for (i = 0; i < SM6225_LMH_DOMAINS; i++)
		report_cap(lmh, i, lmh->tables[i].maximum);
}

static const struct of_device_id lmh_match[] = {
	{ .compatible = "qcom,sm6225-lmh-shared" },
	{}
};
MODULE_DEVICE_TABLE(of, lmh_match);

static struct platform_driver lmh_driver = {
	.driver = {
		.name = "sm6225-lmh",
		.of_match_table = lmh_match,
		.dev_groups = lmh_groups,
		.pm = pm_sleep_ptr(&lmh_pm),
	},
	.probe = lmh_probe,
	.remove = lmh_remove,
};
module_platform_driver(lmh_driver);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("SM6225 shared CPU limit notifications");
