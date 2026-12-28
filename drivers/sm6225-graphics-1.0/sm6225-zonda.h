/* SPDX-License-Identifier: GPL-2.0-only */
#include <linux/delay.h>
#include <linux/iopoll.h>
#include <linux/math64.h>

/*
 * Zonda uses a signed Q16 fraction. In particular 1200 MHz from a
 * 19.2 MHz reference is 63 - 0.5, not 62 + an unsigned fraction.
 * Keep this fix local to GPU PLL0 on kernels with the older clock core.
 */
static unsigned long sm6225_zonda_read_rate(struct clk_hw *hw,
					   unsigned long parent_rate)
{
	struct clk_alpha_pll *pll = container_of(hw, struct clk_alpha_pll, clkr.hw);
	struct regmap *map = pll->clkr.regmap;
	u32 l, alpha;

	if (regmap_read(map, pll->offset + pll->regs[PLL_OFF_L_VAL], &l) ||
	    regmap_read(map, pll->offset + pll->regs[PLL_OFF_ALPHA_VAL], &alpha))
		return 0;

	return parent_rate * l + div_s64((s64)parent_rate * (s16)alpha, 65536);
}

static int sm6225_zonda_set_rate(struct clk_hw *hw, unsigned long rate,
				 unsigned long parent_rate)
{
	struct clk_alpha_pll *pll = container_of(hw, struct clk_alpha_pll, clkr.hw);
	struct regmap *map = pll->clkr.regmap;
	u32 l, alpha, test_ctl, mask, mode;
	u64 scaled;
	int ret;

	if (!parent_rate || rate < pll->vco_table[0].min_freq ||
	    rate > pll->vco_table[0].max_freq)
		return -EINVAL;

	scaled = DIV_ROUND_UP_ULL((u64)rate << 16, parent_rate);
	alpha = scaled & 0xffff;
	l = (scaled + 0x8000) >> 16;
	ret = regmap_write(map, pll->offset + pll->regs[PLL_OFF_ALPHA_VAL], alpha);
	if (ret)
		return ret;
	ret = regmap_write(map, pll->offset + pll->regs[PLL_OFF_L_VAL], l);
	if (ret || !clk_hw_is_enabled(hw))
		return ret;

	/* Preserve the controller's CFA/normal lock selection and settling time. */
	udelay(5);
	ret = regmap_read(map, pll->offset + pll->regs[PLL_OFF_TEST_CTL], &test_ctl);
	if (ret)
		return ret;
	mask = (test_ctl & BIT(16)) ? BIT(29) : BIT(31);
	ret = regmap_read_poll_timeout_atomic(map, pll->offset, mode, mode & mask,
					      1, 1500);
	if (ret)
		return ret;
	udelay(100);
	return 0;
}

static struct clk_ops sm6225_zonda_ops;

static void sm6225_init_zonda_ops(void)
{
	sm6225_zonda_ops = clk_alpha_pll_zonda_ops;
	sm6225_zonda_ops.set_rate = sm6225_zonda_set_rate;
	sm6225_zonda_ops.recalc_rate = sm6225_zonda_read_rate;
}
