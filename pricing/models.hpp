#pragma once

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdint>
#include <numbers>
#include <stdexcept>
#include <utility>
#include <vector>

namespace risq {

struct Option {
    double spot, strike, years, rate, dividend, vol;
    int sign;

    void validate() const {
        if (!(spot > 0 && strike > 0 && years > 0 && vol > 0) ||
            !std::isfinite(spot + strike + years + rate + dividend + vol) ||
            (sign != 1 && sign != -1))
            throw std::invalid_argument("expected a finite option with positive spot, strike, time and vol");
    }

    double payoff(double price) const { return std::max(sign * (price - strike), 0.0); }
};

struct Greeks { double price, delta, gamma, vega, theta, rho; };

inline double cdf(double x) { return 0.5 * std::erfc(-x / std::numbers::sqrt2); }

inline Greeks black_scholes(Option o) {
    o.validate();
    double root = std::sqrt(o.years), sd = o.vol * root;
    double d1 = (std::log(o.spot / o.strike) +
                 (o.rate - o.dividend + 0.5 * o.vol * o.vol) * o.years) / sd;
    double d2 = d1 - sd;
    double qdf = std::exp(-o.dividend * o.years), rdf = std::exp(-o.rate * o.years);
    double s = o.spot * qdf, k = o.strike * rdf;
    double a = o.sign * cdf(o.sign * d1), b = o.sign * cdf(o.sign * d2);
    double density = std::exp(-d1 * d1 / 2) / std::sqrt(2 * std::numbers::pi);
    return {a * s - b * k, a * qdf, qdf * density / (o.spot * sd), s * density * root,
            -s * density * o.vol / (2 * root) + a * o.dividend * s - b * o.rate * k,
            b * k * o.years};
}

inline double implied_vol(Option o, double price) {
    o.validate();
    double s = o.spot * std::exp(-o.dividend * o.years);
    double k = o.strike * std::exp(-o.rate * o.years);
    if (!(std::max(o.sign * (s - k), 0.0) < price && price < (o.sign == 1 ? s : k)))
        throw std::invalid_argument("price must lie strictly within the no-arbitrage bounds");
    double lo = 0, hi = 1;
    o.vol = hi;
    while (black_scholes(o).price < price && hi < 16) o.vol = (hi *= 2);
    if (black_scholes(o).price < price) throw std::invalid_argument("volatility cannot be bracketed");
    for (int i = 0; i < 64; ++i) {
        o.vol = (lo + hi) / 2;
        if (black_scholes(o).price < price) lo = o.vol;
        else hi = o.vol;
    }
    return (lo + hi) / 2;
}

inline double crr(Option o, int steps, bool american) {
    o.validate();
    if (steps < 1 || steps > 8192) throw std::invalid_argument("tree steps must be in [1, 8192]");
    double dt = o.years / steps, dx = o.vol * std::sqrt(dt);
    double down = std::exp(-dx), up = std::exp(dx);
    double p = (std::exp((o.rate - o.dividend) * dt) - down) / (up - down);
    if (!(0 <= p && p <= 1)) throw std::invalid_argument("use more steps for an admissible CRR probability");
    double discount = std::exp(-o.rate * dt);
    std::vector<double> values(steps + 1);
    for (int j = 0; j <= steps; ++j)
        values[j] = o.payoff(o.spot * std::exp((2 * j - steps) * dx));
    for (int i = steps - 1; i >= 0; --i)
        for (int j = 0; j <= i; ++j) {
            values[j] = discount * ((1 - p) * values[j] + p * values[j + 1]);
            if (american) values[j] = std::max(values[j], o.payoff(o.spot * std::exp((2 * j - i) * dx)));
        }
    return values.front();
}

inline double crank_nicolson(Option o, int grid, int steps) {
    o.validate();
    if (grid < 16 || grid > 8192 || steps < 2 || steps > 8192)
        throw std::invalid_argument("use 16-8192 spatial cells and 2-8192 time steps");
    double drift = o.rate - o.dividend - 0.5 * o.vol * o.vol;
    double log_moneyness = std::log(o.spot / o.strike);
    double width = std::max(2.5, std::abs(log_moneyness) + 8 * o.vol * std::sqrt(o.years) +
                                 std::abs(drift * o.years));
    double dx = 2 * width / grid, dt = o.years / steps;
    double diffusion = 0.5 * o.vol * o.vol / (dx * dx);
    double a = dt * (diffusion - drift / (2 * dx)) / 2;
    double b = dt * (-2 * diffusion - o.rate) / 2;
    double c = dt * (diffusion + drift / (2 * dx)) / 2;
    std::vector<double> old(grid + 1), next(grid + 1), upper(grid), inverse(grid);
    double low = o.strike * std::exp(-width), high = o.strike * std::exp(width);
    for (int j = 0; j <= grid; ++j) old[j] = o.payoff(low * std::exp(j * dx));
    for (int j = 1; j < grid; ++j) {
        inverse[j] = 1 / (1 - b + a * upper[j - 1]);
        upper[j] = -c * inverse[j];
    }
    for (int step = 1; step <= steps; ++step) {
        double qdf = std::exp(-o.dividend * dt * step), rdf = std::exp(-o.rate * dt * step);
        next.front() = std::max(o.sign * (low * qdf - o.strike * rdf), 0.0);
        next.back() = std::max(o.sign * (high * qdf - o.strike * rdf), 0.0);
        // Thomas solve after moving both time-dependent boundary terms to the right.
        for (int j = 1; j < grid; ++j) {
            double rhs = a * old[j - 1] + (1 + b) * old[j] + c * old[j + 1];
            if (j == grid - 1) rhs += c * next.back();
            next[j] = (rhs + a * next[j - 1]) * inverse[j];
        }
        for (int j = grid - 2; j > 0; --j) next[j] -= upper[j] * next[j + 1];
        old.swap(next);
    }
    double position = (log_moneyness + width) / dx;
    int i = static_cast<int>(position);
    return std::lerp(old[i], old[i + 1], position - i);
}

inline double heston(Option o, double kappa, double theta, double eta, double rho,
                     double cutoff = 240, int intervals = 8192) {
    o.validate();
    if (!(kappa > 0 && theta > 0 && eta > 0 && std::abs(rho) < 1 &&
          std::isfinite(kappa + theta + eta) && cutoff > 0 && std::isfinite(cutoff) &&
          intervals > 0 && intervals % 2 == 0))
        throw std::invalid_argument("invalid Heston or integration parameters");
    using Complex = std::complex<double>;
    const Complex i(0, 1);
    const double width = eta * eta, h = cutoff / intervals;
    double log_fk = std::log(o.spot / o.strike) + (o.rate - o.dividend) * o.years;
    auto integrand = [&](double u) {
        Complex z(u, -0.5);
        Complex b = kappa - rho * eta * i * z;
        Complex d = std::sqrt(b * b + width * z * (z + i));
        Complex g = (b - d) / (b + d);
        Complex decay = std::exp(-d * o.years);
        Complex c = kappa * theta / width *
                    ((b - d) * o.years - 2.0 * std::log((1.0 - g * decay) / (1.0 - g)));
        Complex v = (b - d) / width * (1.0 - decay) / (1.0 - g * decay);
        return std::real(std::exp(i * u * log_fk + c + v * o.vol * o.vol)) / (u * u + 0.25);
    };
    double integral = integrand(0) + integrand(cutoff);
    for (int j = 1; j < intervals; ++j) integral += (j % 2 ? 4 : 2) * integrand(j * h);
    double spot_pv = o.spot * std::exp(-o.dividend * o.years);
    double strike_pv = o.strike * std::exp(-o.rate * o.years);
    double call = spot_pv - std::sqrt(spot_pv * strike_pv) * integral * h / (3 * std::numbers::pi);
    return o.sign == 1 ? call : call - spot_pv + strike_pv;
}

inline std::uint64_t mix(std::uint64_t n) {
    n = (n ^ (n >> 30)) * 0xbf58476d1ce4e5b9ULL;
    n = (n ^ (n >> 27)) * 0x94d049bb133111ebULL;
    return n ^ (n >> 31);
}

inline double normal(std::uint64_t seed, std::uint64_t sample) {
    auto uniform = [seed](std::uint64_t counter) {
        auto bits = mix(seed + (1 + counter) * 0x9e3779b97f4a7c15ULL);
        return (static_cast<double>(bits >> 12) + 0.5) * 0x1p-52;
    };
    return std::sqrt(-2 * std::log(uniform(2 * sample))) *
           std::cos(2 * std::numbers::pi * uniform(2 * sample + 1));
}

struct Moments {
    double mean = 0, m2 = 0;
    unsigned n = 0;

    void add(double x) {
        double delta = x - mean;
        mean += delta / ++n;
        m2 += delta * (x - mean);
    }
};

enum class Sample { plain, antithetic, control };
struct Estimate { double value, standard_error; unsigned observations, paths; };

inline Estimate monte_carlo(Option o, unsigned n, std::uint64_t seed, Sample method) {
    o.validate();
    if (n < 2 || n > 50'000'000) throw std::invalid_argument("use 2-50000000 observations");
    const double sd = o.vol * std::sqrt(o.years);
    const double drift = (o.rate - o.dividend) * o.years - 0.5 * sd * sd;
    const double discount = std::exp(-o.rate * o.years);
    const double mean_stock = o.spot * std::exp(-o.dividend * o.years);
    auto observe = [&](unsigned j, bool paired) {
        double z = sd * normal(seed, j);
        double s = o.spot * std::exp(drift + z);
        if (!paired) return std::pair{discount * o.payoff(s), discount * s};
        double opposite = o.spot * std::exp(drift - z);
        return std::pair{discount * (o.payoff(s) + o.payoff(opposite)) / 2, discount * (s + opposite) / 2};
    };
    const unsigned pilot = method == Sample::control ? 2048 : 0;
    double covariance = 0, beta = 0;
    Moments payoffs, shares;
    for (unsigned j = 0; j < pilot; ++j) {
        auto [p, s] = observe(j, true);
        double centered_payoff = p - payoffs.mean;
        payoffs.add(p);
        shares.add(s);
        covariance += centered_payoff * (s - shares.mean);
    }
    if (shares.m2 > 0) beta = covariance / shares.m2;
    Moments estimate;
    for (unsigned j = 0; j < n; ++j) {
        auto [p, s] = observe(j + pilot, method != Sample::plain);
        estimate.add(p - beta * (s - mean_stock));
    }
    return {estimate.mean, std::sqrt(estimate.m2 / (n - 1) / n),
            n, method == Sample::plain ? n : 2 * (n + pilot)};
}

}  // namespace risq
