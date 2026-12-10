"""Compare option prices and Greeks against independent QuantLib engines."""

import json
import subprocess
from pathlib import Path

EXE = Path(__file__).resolve().parents[1] / "build/risq"
CASES = (
    (100, 100, 30, 0.03, 0, 0.20, "call"),
    (100, 100, 365, 0.05, 0, 0.20, "put"),
    (87, 100, 730, 0.02, 0.01, 0.34, "call"),
    (125, 100, 180, -0.01, 0.02, 0.28, "put"),
    (100, 110, 365, 0.04, 0.01, 0.32, "call"),
    (90, 100, 180, 0.07, 0.02, 0.18, "put"),
)
HESTON = (2.0, 0.06, 0.45, -0.65)


def price(method, option, *arguments):
    spot, strike, days, rate, dividend, vol, kind = option
    args = (spot, strike, days / 365, rate, dividend, vol, kind, *arguments)
    return json.loads(subprocess.check_output([EXE, method, *map(str, args)], text=True))


def validate():
    import QuantLib as ql

    today = ql.Date(1, 1, 2025)
    ql.Settings.instance().evaluationDate = today
    calendar, dc = ql.NullCalendar(), ql.Actual365Fixed()
    cases = []
    for option in CASES:
        s, k, days, r, q, vol, kind = option
        expiry = today + days
        underlying = ql.QuoteHandle(ql.SimpleQuote(s))
        rates = ql.YieldTermStructureHandle(ql.FlatForward(today, r, dc))
        dividends = ql.YieldTermStructureHandle(ql.FlatForward(today, q, dc))
        volatility = ql.BlackVolTermStructureHandle(ql.BlackConstantVol(today, calendar, vol, dc))
        process = ql.BlackScholesMertonProcess(underlying, dividends, rates, volatility)
        payoff = ql.PlainVanillaPayoff(ql.Option.Call if kind == "call" else ql.Option.Put, k)
        european = ql.VanillaOption(payoff, ql.EuropeanExercise(expiry))
        european.setPricingEngine(ql.AnalyticEuropeanEngine(process))
        reference = {"price": european.NPV(), "delta": european.delta(), "gamma": european.gamma(),
                     "vega": european.vega(), "theta": european.theta(), "rho": european.rho()}
        analytic = price("analytic", option)
        gres = {name: abs(value - reference[name]) for name, value in analytic.items()}
        iv = price("iv", option, reference["price"])["iv"]
        pde = price("pde", option, 1024, 512)["price"]
        tree = price("tree", option, 2048)["price"]
        american = ql.VanillaOption(payoff, ql.AmericanExercise(today, expiry))
        american.setPricingEngine(ql.FdBlackScholesVanillaEngine(process, 400, 400))
        america = price("american", option, 2048)["price"]
        kappa, theta, eta, rho = HESTON
        stochastic = ql.HestonProcess(rates, dividends, underlying, vol**2, kappa, theta, eta, rho)
        heston_model = ql.HestonModel(stochastic)
        european.setPricingEngine(ql.AnalyticHestonEngine(heston_model, 144))
        heston = price("heston", option, *HESTON)["price"]
        errors = {
            "analytic_price": gres["price"], "implied_vol": abs(iv - vol),
            "crr_european": abs(tree - reference["price"]), "crank_nicolson": abs(pde - reference["price"]),
            "crr_american": abs(america - american.NPV()), "heston": abs(heston - european.NPV()),
        }
        limits = {"analytic_price": 1e-10, "implied_vol": 1e-10, "crr_european": 0.01,
                  "crank_nicolson": 0.01, "crr_american": 0.02, "heston": 0.0001}
        for key, error in errors.items():
            if not error <= limits[key]:
                raise AssertionError(f"{option}: {key} error {error} exceeds {limits[key]}")
        if not max(gres.values()) < 1e-9:
            raise AssertionError(f"{option}: analytic Greek comparison failed: {gres}")
        cases.append({"option": option, "absolute_errors": errors, "analytic_absolute_errors": gres,
                      "analytic_reference": reference, "american_reference": american.NPV(),
                      "heston_reference": european.NPV()})
    print(json.dumps({"baseline": f"QuantLib {ql.__version__}", "heston_kappa_theta_eta_rho": HESTON,
                      "cases": cases}, indent=2))


if __name__ == "__main__":
    validate()
