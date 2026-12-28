// SPDX-License-Identifier: GPL-2.0-only
/* File-backed epoch for the PM6125 free-running RTC. Only read the counter. */
#include <linux/module.h>
#include <linux/nvmem-provider.h>
#include <linux/of.h>
#include <linux/platform_device.h>
#include <linux/regmap.h>
#include <linux/timekeeping.h>
#include <linux/unaligned.h>

#define RTC_READ 0x6048

static unsigned int saved_utc, saved_ticks, floor_utc;
module_param(saved_utc, uint, 0400);
module_param(saved_ticks, uint, 0400);
module_param(floor_utc, uint, 0400);

struct rtc_epoch {
	struct regmap *map;
	u32 offset;
};

static int counter_read(struct rtc_epoch *epoch, u32 *ticks)
{
	u8 bytes[4];
	unsigned int low;
	int ret;

	ret = regmap_bulk_read(epoch->map, RTC_READ, bytes, sizeof(bytes));
	if (ret)
		return ret;
	ret = regmap_read(epoch->map, RTC_READ, &low);
	if (ret)
		return ret;
	if (low < bytes[0]) {
		ret = regmap_bulk_read(epoch->map, RTC_READ, bytes, sizeof(bytes));
		if (ret)
			return ret;
	}
	*ticks = get_unaligned_le32(bytes);
	return 0;
}

static ssize_t counter_show(struct device *dev, struct device_attribute *attr,
			    char *buf)
{
	u32 ticks;
	int ret = counter_read(dev_get_drvdata(dev), &ticks);

	if (ret)
		return ret;
	return sysfs_emit(buf, "%u\n", ticks);
}
static DEVICE_ATTR_RO(counter);

static int epoch_read(void *priv, unsigned int pos, void *buf, size_t len)
{
	struct rtc_epoch *epoch = priv;

	if (pos || len != sizeof(u32))
		return -EINVAL;
	put_unaligned_le32(READ_ONCE(epoch->offset), buf);
	return 0;
}

static int epoch_write(void *priv, unsigned int pos, void *buf, size_t len)
{
	struct rtc_epoch *epoch = priv;

	if (pos || len != sizeof(u32))
		return -EINVAL;
	/* The sync service persists trusted UTC/counter pairs on the root disk. */
	WRITE_ONCE(epoch->offset, get_unaligned_le32(buf));
	return 0;
}

static int epoch_probe(struct platform_device *pdev)
{
	struct device *dev = &pdev->dev;
	struct nvmem_config cfg = {
		.dev = dev, .owner = THIS_MODULE,
		.name = "sm6225-rtc-offset", .id = NVMEM_DEVID_NONE,
		.size = sizeof(u32), .word_size = sizeof(u32), .stride = sizeof(u32),
		.root_only = true, .reg_read = epoch_read, .reg_write = epoch_write,
	};
	struct rtc_epoch *epoch;
	u32 ticks;
	u64 utc, candidate;
	bool continued;
	int ret;

	if (!of_device_is_compatible(dev->parent->of_node, "qcom,pm6125"))
		return -ENODEV;
	epoch = devm_kzalloc(dev, sizeof(*epoch), GFP_KERNEL);
	if (!epoch)
		return -ENOMEM;
	epoch->map = dev_get_regmap(dev->parent, NULL);
	if (!epoch->map)
		return -EPROBE_DEFER;
	ret = counter_read(epoch, &ticks);
	if (ret)
		return ret;

	utc = max_t(u64, ktime_get_real_seconds(), floor_utc);
	utc = max_t(u64, utc, saved_utc);
	candidate = (u64)saved_utc + ticks - saved_ticks;
	continued = saved_utc && ticks >= saved_ticks && candidate <= U32_MAX;
	if (continued)
		utc = max(utc, candidate);
	if (utc < 1577836800ULL || utc > U32_MAX)
		return dev_err_probe(dev, -ERANGE, "no valid UTC reference\n");
	epoch->offset = (u32)utc - ticks;
	platform_set_drvdata(pdev, epoch);
	dev_info(dev, "counter=%u utc=%llu source=%s\n", ticks, utc,
		 continued && utc == candidate ? "saved-counter" : "clock-floor");
	cfg.priv = epoch;
	return PTR_ERR_OR_ZERO(devm_nvmem_register(dev, &cfg));
}

static struct attribute *epoch_attrs[] = {
	&dev_attr_counter.attr,
	NULL
};
ATTRIBUTE_GROUPS(epoch);

/* The boot service supplies the saved sample before the RTC probes. */
static const struct of_device_id epoch_match[] = {
	{ .compatible = "qcom,sm6225-rtc-offset" },
	{}
};

static struct platform_driver epoch_driver = {
	.probe = epoch_probe,
	.driver = {
		.name = "sm6225-rtc-offset",
		.of_match_table = epoch_match,
		.dev_groups = epoch_groups,
	},
};
module_platform_driver(epoch_driver);

MODULE_DESCRIPTION("PM6125 RTC epoch provider");
MODULE_LICENSE("GPL");
