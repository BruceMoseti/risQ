"""Render the measured confidence half-width against payoff evaluations."""

import json
import math
from pathlib import Path

study = json.loads((Path(__file__).resolve().parents[1] / "results/monte-carlo-cpu.json").read_text())


def x(payoffs):
    return 86 + 520 * (math.log10(payoffs) - 3) / (math.log10(200_000) - 3)


def y(half_width):
    return 68 + 242 * (math.log10(1.2) - math.log10(half_width)) / (math.log10(1.2) + 2)


print("""<svg xmlns="http://www.w3.org/2000/svg" width="700" height="397" viewBox="0 0 700 397" role="img" aria-labelledby="title desc">
  <title id="title">Variance reduction at equal pricing precision</title>
  <desc id="desc">Log-log plot of the median 95 percent confidence half-width in dollars over 32 seeds, by payoff evaluations including the pilot.</desc>
  <rect width="700" height="397" fill="white"/>
  <g style="font: 15px sans-serif" fill="#24313b">
  <text x="25" y="31" font-size="22" font-weight="bold">Variance reduction cuts pricing work</text>
  <text x="25" y="53">Median 95% interval half-width across 32 seeds (USD)</text>""")
for tick in (1, 0.3, 0.1, 0.03, 0.01):
    dash = 'stroke-dasharray="5 4"' if tick == study["target_ci_half_width"] else ""
    print(f'  <path d="M86 {y(tick):.1f}H606" stroke="#bbc7ce" {dash}/>')
    print(f'  <text x="75" y="{y(tick)+5:.1f}" text-anchor="end">${tick:g}</text>')
for tick in (1_000, 10_000, 100_000):
    print(f'  <text x="{x(tick):.1f}" y="333" text-anchor="middle">{tick:,}</text>')
print('  <path d="M86 68V310H606" fill="none" stroke="#40545f"/>')
for index, (method, color, title) in enumerate(zip(
    study["results"], ("#647a88", "#c16221", "#146e58"),
    ("Plain", "Antithetic", "Antithetic + control"), strict=True,
)):
    points = [(x(row["payoff_evaluations_including_pilot"]), y(row["median_ci95_half_width"]))
              for row in study["results"][method]]
    path = " ".join(f"{a:.1f},{b:.1f}" for a, b in points)
    print(f'  <polyline points="{path}" fill="none" stroke="{color}" stroke-width="2.5"/>')
    for a, b in points:
        print(f'  <circle cx="{a:.1f}" cy="{b:.1f}" r="4" fill="{color}"/>')
    print(f'  <text x="{97 + 155 * index}" y="381" fill="{color}">{title}</text>')
print('  <text x="345" y="354" text-anchor="middle">Payoff evaluations (log scale, including pilot)</text>')
print("  </g>\n</svg>")
