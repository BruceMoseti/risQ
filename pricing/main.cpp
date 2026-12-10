#include "models.hpp"

#include <charconv>
#include <chrono>
#include <iomanip>
#include <iostream>
#include <string_view>

template <typename T>
T number(std::string_view s) {
    T value{};
    auto [end, error] = std::from_chars(s.data(), s.data() + s.size(), value);
    if (error != std::errc{} || end != s.data() + s.size()) throw std::invalid_argument("bad number");
    return value;
}

int main(int argc, char** argv) {
    try {
        if (argc < 9) throw std::invalid_argument(
            "usage: risq METHOD SPOT STRIKE YEARS RATE DIVIDEND VOL call|put [METHOD ARGUMENTS]");
        std::string_view method = argv[1], kind = argv[8];
        if (kind != "call" && kind != "put") throw std::invalid_argument("use call or put");
        risq::Option o{number<double>(argv[2]), number<double>(argv[3]), number<double>(argv[4]),
                       number<double>(argv[5]), number<double>(argv[6]), number<double>(argv[7]),
                       kind == "call" ? 1 : -1};
        std::cout << std::setprecision(17);
        if (method == "analytic" && argc == 9) {
            auto [p, d, g, v, t, r] = risq::black_scholes(o);
            std::cout << "{\"price\":" << p << ",\"delta\":" << d << ",\"gamma\":" << g
                      << ",\"vega\":" << v << ",\"theta\":" << t << ",\"rho\":" << r << "}\n";
        } else if (method == "iv" && argc == 10) {
            std::cout << "{\"iv\":" << risq::implied_vol(o, number<double>(argv[9])) << "}\n";
        } else if ((method == "tree" || method == "american") && argc == 10) {
            std::cout << "{\"price\":" << risq::crr(o, number<int>(argv[9]), method == "american") << "}\n";
        } else if (method == "pde" && argc == 11) {
            std::cout << "{\"price\":" << risq::crank_nicolson(o, number<int>(argv[9]), number<int>(argv[10])) << "}\n";
        } else if (method == "heston" && argc == 13) {
            std::cout << "{\"price\":" << risq::heston(o, number<double>(argv[9]), number<double>(argv[10]),
                                                       number<double>(argv[11]), number<double>(argv[12])) << "}\n";
        } else if (method == "mc" && argc == 12) {
            std::string_view label = argv[9];
            if (label != "plain" && label != "antithetic" && label != "control")
                throw std::invalid_argument("use plain, antithetic or control");
            auto arm = label == "plain" ? risq::Sample::plain :
                       label == "antithetic" ? risq::Sample::antithetic : risq::Sample::control;
            auto start = std::chrono::steady_clock::now();
            auto [p, se, n, paths] = risq::monte_carlo(o, number<unsigned>(argv[10]),
                                                      number<std::uint64_t>(argv[11]), arm);
            auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - start);
            std::cout << "{\"price\":" << p << ",\"se\":" << se << ",\"observations\":" << n
                      << ",\"payoffs\":" << paths << ",\"kernel_ns\":" << ns.count() << "}\n";
        } else {
            throw std::invalid_argument("invalid method or argument count");
        }
    } catch (const std::exception& error) {
        std::cerr << "risq: " << error.what() << '\n';
        return 2;
    }
}
