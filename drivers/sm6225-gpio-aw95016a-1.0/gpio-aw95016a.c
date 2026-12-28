// SPDX-License-Identifier: GPL-2.0-only
/* AW95016A, two banks of eight lines. Leave unrelated pin settings intact. */
#include <linux/delay.h>
#include <linux/gpio/consumer.h>
#include <linux/gpio/driver.h>
#include <linux/i2c.h>
#include <linux/module.h>
#include <linux/regmap.h>

#define AW_INPUT    0x00
#define AW_OUTPUT   0x02
#define AW_DIR      0x06
#define AW_ID       0x70
#define AW_ID_VALUE 0x80

static int aw_read(struct gpio_chip *chip, unsigned int reg, unsigned int pin)
{
	unsigned int val;
	int ret = regmap_read(gpiochip_get_data(chip), reg + pin / 8, &val);

	if (ret)
		return ret;
	return !!(val & BIT(pin % 8));
}

static int aw_write(struct gpio_chip *chip, unsigned int reg,
		    unsigned int pin, bool high)
{
	unsigned int mask = BIT(pin % 8);

	return regmap_update_bits(gpiochip_get_data(chip), reg + pin / 8,
				  mask, high ? mask : 0);
}

static int aw_get(struct gpio_chip *chip, unsigned int pin)
{
	return aw_read(chip, AW_INPUT, pin);
}

static int aw_set(struct gpio_chip *chip, unsigned int pin, int val)
{
	return aw_write(chip, AW_OUTPUT, pin, val);
}

static int aw_direction(struct gpio_chip *chip, unsigned int pin)
{
	int output = aw_read(chip, AW_DIR, pin);

	if (output < 0)
		return output;
	return output ? GPIO_LINE_DIRECTION_OUT : GPIO_LINE_DIRECTION_IN;
}

static int aw_input(struct gpio_chip *chip, unsigned int pin)
{
	return aw_write(chip, AW_DIR, pin, false);
}

static int aw_output(struct gpio_chip *chip, unsigned int pin, int val)
{
	int ret = aw_set(chip, pin, val);

	/* Never enable the output driver if updating the latch failed. */
	return ret ? ret : aw_write(chip, AW_DIR, pin, true);
}

static void aw_hold_reset(void *reset)
{
	gpiod_set_value_cansleep(reset, 1);
}

static int aw_probe(struct i2c_client *client)
{
	static const struct regmap_config config = {
		.reg_bits = 8, .val_bits = 8, .max_register = AW_ID,
	};
	struct device *dev = &client->dev;
	struct gpio_desc *reset;
	struct gpio_chip *chip;
	struct regmap *map;
	unsigned int id;
	int ret;

	map = devm_regmap_init_i2c(client, &config);
	if (IS_ERR(map))
		return PTR_ERR(map);

	reset = devm_gpiod_get(dev, "reset", GPIOD_OUT_LOW);
	if (IS_ERR(reset))
		return dev_err_probe(dev, PTR_ERR(reset), "reset GPIO\n");
	ret = devm_add_action_or_reset(dev, aw_hold_reset, reset);
	if (ret)
		return ret;
	usleep_range(25000, 30000);
	ret = regmap_read(map, AW_ID, &id);
	if (ret)
		return dev_err_probe(dev, ret, "chip ID read failed\n");
	if (id != AW_ID_VALUE)
		return dev_err_probe(dev, -ENODEV, "unexpected ID 0x%02x\n", id);

	chip = devm_kzalloc(dev, sizeof(*chip), GFP_KERNEL);
	if (!chip)
		return -ENOMEM;
	chip->label = dev_name(dev);
	chip->parent = dev;
	chip->owner = THIS_MODULE;
	chip->base = -1;
	chip->ngpio = 16;
	chip->can_sleep = true;
	chip->get_direction = aw_direction;
	chip->direction_input = aw_input;
	chip->direction_output = aw_output;
	chip->get = aw_get;
	chip->set = aw_set;
	return devm_gpiochip_add_data(dev, chip, map);
}

static const struct of_device_id aw_match[] = {
	{ .compatible = "awinic,aw95016a" },
	{}
};
MODULE_DEVICE_TABLE(of, aw_match);

static struct i2c_driver aw_driver = {
	.driver = {
		.name = "gpio-aw95016a",
		.of_match_table = aw_match,
	},
	.probe = aw_probe,
};
module_i2c_driver(aw_driver);

MODULE_DESCRIPTION("AW95016A I2C GPIO expander");
MODULE_LICENSE("GPL");
