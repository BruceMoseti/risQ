import math
import subprocess
import unittest

from validate import EXE, price


class PricingTests(unittest.TestCase):
    def test_at_the_money_price_and_implied_vol(self):
        option = (100, 100, 365, 0.05, 0, 0.20, "call")
        call = price("analytic", option)
        self.assertAlmostEqual(call["price"], 10.450583572185565, places=11)
        self.assertAlmostEqual(price("iv", option, call["price"])["iv"], 0.20, places=12)
        put = price("analytic", (*option[:-1], "put"))
        self.assertAlmostEqual(call["price"] - put["price"], 100 - 100 * math.exp(-0.05), places=11)

    def test_american_put_can_exercise_early_and_pde_refines(self):
        option = (90, 100, 365, 0.08, 0, 0.24, "put")
        analytic = price("analytic", option)["price"]
        fairly_coarse = price("pde", option, 128, 64)["price"]
        fine = price("pde", option, 1024, 512)["price"]
        self.assertLess(abs(fine - analytic), abs(fairly_coarse - analytic))
        self.assertLess(abs(fine - analytic), 0.005)
        self.assertGreater(price("american", option, 1024)["price"], analytic + 0.5)

    def test_control_variate_uses_pairs_and_tracks_analytical_price(self):
        option = (100, 100, 365, 0.03, 0.01, 0.25, "call")
        base = price("analytic", option)["price"]
        raw = price("mc", option, "plain", 65536, 72)
        controlled = price("mc", option, "control", 16384, 72)
        self.assertEqual(controlled["payoffs"], 2 * (16384 + 2048))
        self.assertLess(controlled["se"], raw["se"])
        self.assertLess(abs(controlled["price"] - base), 4 * controlled["se"])

    def test_invalid_volatility_price_is_not_silently_clipped(self):
        run = subprocess.run([EXE, "iv", "100", "100", "1", "0.05", "0", "0.20", "call", "100"],
                             capture_output=True, text=True)
        self.assertEqual(run.returncode, 2)
        self.assertIn("no-arbitrage", run.stderr)
