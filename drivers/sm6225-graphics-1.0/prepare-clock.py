"""Prepare the GPU clock source from the SM6225 DKMS clock package."""

import argparse
import shutil
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("clock_dir", type=Path)
    args = parser.parse_args()
    root = Path(__file__).resolve().parent
    source = (args.clock_dir / "gpucc-sm6225.c").read_text()
    replacements = [
        ('"dt-bindings/clock/qcom,sm6115-gpucc.h"', '"clk/dt-bindings/clock/qcom,sm6115-gpucc.h"'),
        ('#include "reset.h"', '#include "reset.h"\n#include "sm6225-zonda.h"'),
        ("&clk_alpha_pll_zonda_ops", "&sm6225_zonda_ops"),
        ("qcom,sm6225-gpucc", "qcom,sm6225-gpucc-zonda"),
        ('"sm6225-gpucc"', '"sm6225-gpucc-zonda"'),
        ("regmap = qcom_cc_map(", "sm6225_init_zonda_ops();\n\tregmap = qcom_cc_map("),
    ]
    for old, new in replacements:
        if source.count(old) != 1:
            raise ValueError(f"Unexpected GPU clock source near {old}")
        source = source.replace(old, new)

    headers = root / "clk"
    headers.mkdir(exist_ok=True)
    for header in args.clock_dir.glob("*.h"):
        shutil.copyfile(header, headers / header.name)
    binding = Path("dt-bindings/clock/qcom,sm6115-gpucc.h")
    (headers / binding.parent).mkdir(parents=True, exist_ok=True)
    shutil.copyfile(args.clock_dir / binding, headers / binding)
    (root / "gpucc-sm6225-zonda.c").write_text(source)


if __name__ == "__main__":
    main()
