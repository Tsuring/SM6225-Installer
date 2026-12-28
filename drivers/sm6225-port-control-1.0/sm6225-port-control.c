// SPDX-License-Identifier: GPL-2.0-only
/* Exclusive external supply and input leases. No serial payload interface. */
#include <linux/fs.h>
#include <linux/gpio/consumer.h>
#include <linux/gpio/driver.h>
#include <linux/gpio/machine.h>
#include <linux/miscdevice.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/pinctrl/consumer.h>
#include <linux/pinctrl/machine.h>
#include <linux/pinctrl/pinconf-generic.h>
#include <linux/uaccess.h>

#define TLMM_NODE "/soc@0/pinctrl@500000"
#define EX_NODE "/i2c-camera-gpio/gpio@20"
#define SERIAL_DEV "sm6225-rs232-control"
#define SENSE_DEV "sm6225-dongle-control"

static struct gpiod_lookup_table serial_lookup = {
	.dev_id = SERIAL_DEV,
	.table = { GPIO_LOOKUP("500000.pinctrl", 52, "power", GPIO_ACTIVE_HIGH), {} },
};
static struct gpiod_lookup_table sense_lookup = {
	.dev_id = SENSE_DEV,
	.table = {
		GPIO_LOOKUP_IDX("500000.pinctrl", 24, "sense", 0, GPIO_ACTIVE_HIGH),
		GPIO_LOOKUP_IDX("500000.pinctrl", 27, "sense", 1, GPIO_ACTIVE_HIGH),
		GPIO_LOOKUP(NULL, 11, "power", GPIO_ACTIVE_HIGH), {}
	},
};

static struct gpio_device *tlmm, *expander;
static const unsigned int pins[] = { 24, 27 };

#define PAD_CONFIG(ma, bias) { PIN_CONF_PACKED(PIN_CONFIG_DRIVE_STRENGTH, ma), \
			       PIN_CONF_PACKED(bias, 1) }
static unsigned long idle_cfg[] = PAD_CONFIG(2, PIN_CONFIG_BIAS_PULL_DOWN);
static unsigned long serial_cfg[] = PAD_CONFIG(8, PIN_CONFIG_BIAS_PULL_UP);
static unsigned long sense_cfg[] = PAD_CONFIG(16, PIN_CONFIG_BIAS_PULL_UP);
#define PORT_GROUP(dev, state, group, cfg) \
	PIN_MAP_CONFIGS_GROUP(dev, state, "500000.pinctrl", group, cfg)
static const struct pinctrl_map maps[] = {
	PORT_GROUP(SERIAL_DEV, "enabled", "gpio52", serial_cfg),
	PORT_GROUP(SERIAL_DEV, "released", "gpio52", idle_cfg),
	PORT_GROUP(SENSE_DEV, "enabled", "gpio24", sense_cfg),
	PORT_GROUP(SENSE_DEV, "enabled", "gpio27", sense_cfg),
	PORT_GROUP(SENSE_DEV, "released", "gpio24", idle_cfg),
	PORT_GROUP(SENSE_DEV, "released", "gpio27", idle_cfg),
};

struct port {
	struct gpio_desc *power, *io[2];
	struct pinctrl *ctrl;
	struct pinctrl_state *released;
	bool serial, configured, driven;
};

static void restore(struct port *p)
{
	int i;

	if (p->driven) {
		if (gpiod_direction_output(p->power, 0))
			pr_err("sm6225-port: supply deassert failed\n");
		if (gpiod_direction_input(p->power))
			pr_err("sm6225-port: supply release failed\n");
	}
	if (p->configured && pinctrl_select_state(p->ctrl, p->released))
		pr_err("sm6225-port: pad restore failed\n");
	if (!IS_ERR_OR_NULL(p->ctrl))
		pinctrl_put(p->ctrl);
	if (p->power)
		gpiod_put(p->power);
	for (i = 0; i < ARRAY_SIZE(pins); i++) {
		if (!p->io[i])
			continue;
		gpiod_put(p->io[i]);
	}
	kfree(p);
}

static int acquire(struct device *dev, struct gpio_desc **out, const char *name,
		   int index, struct gpio_device *bank, int offset)
{
	struct gpio_desc *d = gpiod_get_index(dev, name, index, GPIOD_ASIS);

	if (IS_ERR(d))
		return PTR_ERR(d);
	*out = d;
	if (d != gpio_device_get_desc(bank, offset) || gpiod_is_active_low(d) ||
	    gpiod_get_direction(d) != 1)
		return -EBUSY;
	return 0;
}

static struct miscdevice serial, sense;

static int port_open(struct inode *inode, struct file *file)
{
	struct miscdevice *misc = file->private_data;
	struct pinctrl_state *enabled;
	struct port *p;
	int ret, i;

	if (!capable(CAP_SYS_ADMIN) || (file->f_flags & O_ACCMODE) != O_RDWR)
		return -EPERM;
	p = kzalloc(sizeof(*p), GFP_KERNEL);
	if (!p)
		return -ENOMEM;
	p->serial = misc == &serial;
	ret = acquire(misc->this_device, &p->power, "power", 0,
		      p->serial ? tlmm : expander, p->serial ? 52 : 11);
	if (ret)
		goto fail;
	if (p->serial) {
		if (gpiod_get_value_cansleep(p->power) != 0) {
			ret = -EBUSY;
			goto fail;
		}
	} else {
		for (i = 0; i < ARRAY_SIZE(pins); i++) {
			ret = acquire(misc->this_device, &p->io[i], "sense", i, tlmm, pins[i]);
			if (ret)
				goto fail;
		}
	}
	p->ctrl = pinctrl_get(misc->this_device);
	if (IS_ERR(p->ctrl)) {
		ret = PTR_ERR(p->ctrl);
		goto fail;
	}
	p->released = pinctrl_lookup_state(p->ctrl, "released");
	enabled = pinctrl_lookup_state(p->ctrl, "enabled");
	if (IS_ERR(p->released) || IS_ERR(enabled)) {
		ret = -EINVAL;
		goto fail;
	}
	p->configured = true;
	ret = pinctrl_select_state(p->ctrl, enabled);
	if (ret)
		goto fail;
	p->driven = true;
	ret = gpiod_direction_output(p->power, 1);
	if (ret)
		goto fail;
	file->private_data = p;
	return nonseekable_open(inode, file);
fail:
	restore(p);
	return ret;
}

static ssize_t port_read(struct file *file, char __user *to, size_t size, loff_t *pos)
{
	struct port *p = file->private_data;
	u8 sample[3] = {};
	int i, v;

	if (size < sizeof(sample))
		return -EINVAL;
	v = gpiod_get_value_cansleep(p->power);
	if (v < 0)
		return v;
	sample[0] = v;
	if (!p->serial) {
		for (i = 0; i < ARRAY_SIZE(pins); i++) {
			v = gpiod_get_value_cansleep(p->io[i]);
			if (v < 0)
				return v;
			sample[i+1] = v;
		}
	}
	return copy_to_user(to, sample, sizeof(sample)) ? -EFAULT : sizeof(sample);
}

static int port_close(struct inode *inode, struct file *file)
{
	restore(file->private_data);
	return 0;
}

static const struct file_operations ops = {
	.owner = THIS_MODULE, .open = port_open, .release = port_close, .read = port_read,
};
static struct miscdevice serial = {
	.minor = MISC_DYNAMIC_MINOR, .name = SERIAL_DEV, .mode = 0600, .fops = &ops,
};
static struct miscdevice sense = {
	.minor = MISC_DYNAMIC_MINOR, .name = SENSE_DEV, .mode = 0600, .fops = &ops,
};

static struct gpio_device *bank_at(const char *path, const char *compatible)
{
	struct device_node *np = of_find_node_by_path(path);
	struct gpio_device *bank = NULL;

	if (np && of_device_is_compatible(np, compatible))
		bank = gpio_device_find_by_fwnode(of_fwnode_handle(np));
	of_node_put(np);
	return bank;
}

static void drop_lookups(void)
{
	pinctrl_unregister_mappings(maps);
	gpiod_remove_lookup_table(&sense_lookup);
	gpiod_remove_lookup_table(&serial_lookup);
	gpio_device_put(expander);
	gpio_device_put(tlmm);
}

static int __init port_init(void)
{
	int ret;

	if (!of_machine_is_compatible("qcom,sm6225-qcm4325"))
		return -ENODEV;
	tlmm = bank_at(TLMM_NODE, "qcom,sm6115-tlmm");
	if (!tlmm)
		return -ENODEV;
	expander = bank_at(EX_NODE, "awinic,aw95016a");
	if (!expander) {
		gpio_device_put(tlmm);
		return -ENODEV;
	}
	sense_lookup.table[2].key = gpio_device_get_label(expander);
	ret = pinctrl_register_mappings(maps, ARRAY_SIZE(maps));
	if (ret) {
		gpio_device_put(expander);
		gpio_device_put(tlmm);
		return ret;
	}
	gpiod_add_lookup_table(&serial_lookup);
	gpiod_add_lookup_table(&sense_lookup);
	ret = misc_register(&serial);
	if (ret)
		goto fail;
	ret = misc_register(&sense);
	if (!ret)
		return 0;
	misc_deregister(&serial);
fail:
	drop_lookups();
	return ret;
}

static void __exit port_exit(void)
{
	misc_deregister(&sense);
	misc_deregister(&serial);
	drop_lookups();
}
module_init(port_init);
module_exit(port_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("SM6225 serial supply and accessory sense control");
