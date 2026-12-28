// SPDX-License-Identifier: GPL-2.0-only
#include <linux/delay.h>
#include <linux/gpio/consumer.h>
#include <linux/gpio/driver.h>
#include <linux/io.h>
#include <linux/irqflags.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/platform_device.h>
#include <sound/soc.h>

#define SM6225_SPK_GPIO 107
#define SM6225_SOUTH_BASE 0x900000
#define SM6225_GPIO_STRIDE 0x1000
#define SM6225_GPIO_MUX GENMASK(5, 2)
#define SM6225_GPIO_OE BIT(9)
#define SM6225_EGPIO_PRESENT BIT(11)
#define SM6225_GPIO_OWNER BIT(12)

static void sm6225_release_speaker_pad(void *data)
{
	void __iomem *ctl = (void __iomem *)data;
	u32 val = readl(ctl);

	if ((val & SM6225_EGPIO_PRESENT) && !(val & SM6225_GPIO_MUX))
		writel(val & ~SM6225_GPIO_OWNER, ctl);
}

/* The SM6115 TLMM driver does not select local ownership of this SM6225 pad.
 * Only touch the enable line after its GPIO descriptor is exclusively held low.
 * A pinctrl driver which already selected the local owner needs no workaround.
 */
static int sm6225_claim_speaker_pad(struct device *dev, struct gpio_desc *enable)
{
	struct gpio_chip *gc = gpiod_to_chip(enable);
	struct resource *south;
	void __iomem *ctl;
	u32 val;

	if (!of_machine_is_compatible("qcom,sm6225") ||
	    gpiod_hwgpio(enable) != SM6225_SPK_GPIO)
		return 0;
	if (!gc || !gc->parent || gc->parent->bus != &platform_bus_type ||
	    !of_device_is_compatible(gc->parent->of_node, "qcom,sm6115-tlmm") ||
	    gpiod_is_active_low(enable))
		return -ENODEV;
	south = platform_get_resource_byname(to_platform_device(gc->parent),
					    IORESOURCE_MEM, "south");
	if (!south || south->start != SM6225_SOUTH_BASE ||
	    resource_size(south) < SM6225_GPIO_STRIDE * SM6225_SPK_GPIO + 8)
		return -EINVAL;
	ctl = devm_ioremap(dev, south->start + SM6225_GPIO_STRIDE * SM6225_SPK_GPIO, 8);
	if (!ctl)
		return -ENOMEM;
	val = readl(ctl);
	if (!(val & SM6225_EGPIO_PRESENT) || (val & SM6225_GPIO_OWNER))
		return 0;
	if ((val & SM6225_GPIO_MUX) || !(val & SM6225_GPIO_OE) ||
	    (readl(ctl + 4) & BIT(1)))
		return -EBUSY;
	writel(val | SM6225_GPIO_OWNER, ctl);
	if (readl(ctl) != (val | SM6225_GPIO_OWNER)) {
		sm6225_release_speaker_pad(ctl);
		return -EIO;
	}
	return devm_add_action_or_reset(dev, sm6225_release_speaker_pad, ctl);
}

static void sm6225_speaker_disable(void *data)
{
	gpiod_set_value(data, 0);
}

static int sm6225_speaker_event(struct snd_soc_dapm_widget *widget,
			       struct snd_kcontrol *control, int event)
{
	struct snd_soc_component *component = snd_soc_dapm_to_component(widget->dapm);
	struct gpio_desc *enable = snd_soc_component_get_drvdata(component);
	unsigned long flags;
	int pulse, ret, low, high;

	/* Keep the original speaker shutdown edge. Also release on supply loss. */
	if (event == SND_SOC_DAPM_PRE_PMD || event == SND_SOC_DAPM_POST_PMD) {
		sm6225_speaker_disable(enable);
		return 0;
	}
	if (event != SND_SOC_DAPM_PRE_PMU)
		return 0;

	/* Give the mode latch a full reset even on rapid PCM reopen. */
	ret = gpiod_set_value(enable, 0);
	if (ret)
		return ret;
	usleep_range(1000, 1200);
	low = gpiod_get_raw_value(enable);

	/* Keep the four rising edges together. Only the pulse train needs IRQ masking. */
	local_irq_save(flags);
	for (pulse = 0; pulse < 4; pulse++) {
		if (pulse) {
			ret = gpiod_set_value(enable, 0);
			if (ret)
				break;
			udelay(5);
		}
		ret = gpiod_set_value(enable, 1);
		if (ret)
			break;
		if (pulse != 3)
			udelay(5);
	}
	local_irq_restore(flags);
	if (ret) {
		sm6225_speaker_disable(enable);
		return ret;
	}

	/* Let the final high latch before DAPM starts the AUX DAC. */
	usleep_range(1000, 1200);
	high = gpiod_get_raw_value(enable);
	if (low != 0 || high != 1)
		dev_warn_ratelimited(component->dev, "Unexpected enable input %d -> %d\n",
				     low, high);
	else
		dev_dbg(component->dev, "Enable input %d -> %d\n", low, high);
	return 0;
}

static const struct snd_soc_dapm_widget sm6225_speaker_widgets[] = {
	SND_SOC_DAPM_INPUT("INL"),
	/* Supply events precede the codec DAC and AUX PGA power-up. */
	SND_SOC_DAPM_SUPPLY("Mode", SND_SOC_NOPM, 0, 0, sm6225_speaker_event,
			    SND_SOC_DAPM_PRE_PMU | SND_SOC_DAPM_POST_PMD),
	SND_SOC_DAPM_SPK("OUTL", sm6225_speaker_event),
};

static const struct snd_soc_dapm_route sm6225_speaker_routes[] = {
	{ "OUTL", NULL, "INL" },
	{ "OUTL", NULL, "Mode" },
};

static const struct snd_soc_component_driver sm6225_speaker_component = {
	.dapm_widgets = sm6225_speaker_widgets,
	.num_dapm_widgets = ARRAY_SIZE(sm6225_speaker_widgets),
	.dapm_routes = sm6225_speaker_routes,
	.num_dapm_routes = ARRAY_SIZE(sm6225_speaker_routes),
};

static int sm6225_speaker_probe(struct platform_device *pdev)
{
	struct device *dev = &pdev->dev;
	struct gpio_desc *enable;
	int ret;

	enable = devm_gpiod_get(dev, "enable", GPIOD_OUT_LOW);
	if (IS_ERR(enable))
		return dev_err_probe(dev, PTR_ERR(enable), "Cannot request enable GPIO\n");
	if (gpiod_cansleep(enable))
		return dev_err_probe(dev, -EINVAL, "Enable GPIO must support pulse timing\n");

	ret = sm6225_claim_speaker_pad(dev, enable);
	if (ret)
		return dev_err_probe(dev, ret, "Cannot select speaker enable pad\n");

	ret = devm_add_action_or_reset(dev, sm6225_speaker_disable, enable);
	if (ret)
		return ret;

	platform_set_drvdata(pdev, enable);
	return devm_snd_soc_register_component(dev, &sm6225_speaker_component, NULL, 0);
}

static const struct of_device_id sm6225_speaker_of_match[] = {
	{ .compatible = "qcom,sm6225-ext-spk-amp" },
	{ }
};
MODULE_DEVICE_TABLE(of, sm6225_speaker_of_match);

static struct platform_driver sm6225_speaker_driver = {
	.probe = sm6225_speaker_probe,
	.driver = {
		.name = "sm6225-ext-spk-amp",
		.of_match_table = sm6225_speaker_of_match,
	},
};
module_platform_driver(sm6225_speaker_driver);

MODULE_DESCRIPTION("SM6225 pulse-controlled speaker amplifier");
MODULE_LICENSE("GPL");
