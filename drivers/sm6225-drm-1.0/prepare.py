"""Apply SM6225 display fixes to the Ubuntu 7.0 MSM and DISPCC sources."""

import argparse
from pathlib import Path
import shutil


ROOT = Path(__file__).resolve().parent


def replace(source, old, new, count=1):
    if new in source and old not in source:
        return source
    if source.count(old) != count:
        raise ValueError(f"Unexpected source near {old}")
    return source.replace(old, new)


def prepare_adreno():
    path = ROOT / "drivers/gpu/drm/msm/adreno/a6xx_gpu.c"
    source = path.read_text()
    source = replace(
        source,
        "if (adreno_is_a610(gpu)) {\n\t\tcfg->highest_bank_bit = 13;",
        """if (adreno_is_a610(gpu)) {
		/* SM6225 uses the same UBWC bank layout for scanout and rendering. */
		cfg->highest_bank_bit = of_machine_is_compatible("qcom,sm6225") ?
			common_cfg->highest_bank_bit : 13;""",
    )
    if "#include <linux/of.h>" not in source:
        source = source.replace("#include <linux/devfreq.h>",
                                "#include <linux/devfreq.h>\n#include <linux/of.h>")
    path.write_text(source)


def prepare_dispcc(clock):
    source = (clock / "dispcc-sm6225.c").read_text()
    binding = Path("dt-bindings/clock/qcom,sm6115-dispcc.h")
    source = source.replace(f"<{binding}>", f'"{binding}"')
    source = replace(source, f'"{binding}"', f'"clk/{binding}"')
    source = replace(source, "qcom,sm6225-dispcc", "qcom,sm6225-dispcc-dsi")
    source = replace(source, '"sm6225-dispcc"', '"sm6225-dispcc-dsi"')
    # The DSI PLL is unavailable at orphan reparent time. Enable the clock
    # and its parent during rate programming, after PHY configuration.
    source = replace(
        source,
        "CLK_SET_RATE_PARENT | CLK_OPS_PARENT_ENABLE | CLK_GET_RATE_NOCACHE",
        "CLK_SET_RATE_PARENT | CLK_SET_RATE_UNGATE | CLK_GET_RATE_NOCACHE",
        2,
    )
    # The first DPU OPP transition must latch while the Lucid PLL is running.
    source = replace(source, '.name = "disp_cc_pll0",',
                     '.name = "disp_cc_pll0",\n\t\t\t.flags = CLK_SET_RATE_UNGATE,')
    source = replace(source, "struct regmap *regmap;\n", "struct regmap *regmap;\n\tint ret;\n")
    source = replace(
        source,
        "return qcom_cc_really_probe(&pdev->dev, &disp_cc_sm6225_desc, regmap);",
        """/*
	 * clk_trion_pll_configure() skips a running firmware PLL. Restore
	 * PLL_UPDATE_BYPASS so that the ACK stays asserted until the Lucid
	 * rate callback clears UPDATE. Leave the firmware rate untouched.
	 */
	ret = regmap_update_bits(regmap, disp_cc_pll0.offset, BIT(23), BIT(23));
	if (ret)
		return dev_err_probe(&pdev->dev, ret, "Cannot set Lucid latch mode\\n");

	return qcom_cc_really_probe(&pdev->dev, &disp_cc_sm6225_desc, regmap);""",
    )
    headers = ROOT / "clk"
    (headers / binding.parent).mkdir(parents=True, exist_ok=True)
    for header in clock.glob("*.h"):
        shutil.copyfile(header, headers / header.name)
    shutil.copyfile(clock / binding, headers / binding)
    (ROOT / "dispcc-sm6225-dsi.c").write_text(source)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--clock-dir", type=Path, default=Path("/usr/src/sm6225-drivers-1.0/clk"))
    args = parser.parse_args()
    prepare_adreno()
    prepare_dispcc(args.clock_dir)
