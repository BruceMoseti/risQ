"""Compare the work needed to hit an accuracy target, not paths per second."""

import json
import math
import platform
from statistics import median

from validate import price

OPTION = (100, 100, 365, 0.03, 0.01, 0.25, "call")
TARGET = 0.10
SEEDS = range(100, 132)
BUDGETS = (1024, 4096, 16384, 65536)

if __name__ == "__main__":
    analytic = price("analytic", OPTION)["price"]
    results = {}
    for method in ("plain", "antithetic", "control"):
        rows = []
        for n in BUDGETS:
            trials = [price("mc", OPTION, method, n, seed) for seed in SEEDS]
            rows.append({
                "observations": n, "payoff_evaluations_including_pilot": trials[0]["payoffs"],
                "median_ci95_half_width": median(1.96 * row["se"] for row in trials),
                "covered": sum(abs(row["price"] - analytic) <= 1.96 * row["se"] for row in trials),
                "rmse": math.sqrt(sum((row["price"] - analytic)**2 for row in trials) / len(trials)),
                "median_kernel_ns": median(row["kernel_ns"] for row in trials),
            })
        results[method] = rows
    print(json.dumps({"option": OPTION, "analytical_price": analytic, "target_ci_half_width": TARGET,
                      "replicates": len(SEEDS), "first_seed": SEEDS.start, "platform": platform.platform(),
                      "results": results}, indent=2))
