# risQ

**Numerical pricing with an explicit error budget, and an embedded store that
keeps a record of every committed version.** Both components run on their own.

## Pricing: How much work buys ten-cent precision?

The C++20 engine prices European and American options. It implements
Black-Scholes-Merton with analytical Greeks, bisection for implied volatility,
Cox-Ross-Rubinstein trees, a log-price Crank-Nicolson solver, Fourier pricing
under Heston, and exact-terminal GBM Monte Carlo. QuantLib is an independent
reference, not an engine dependency.

| Method | Maximum absolute error over six synthetic contracts |
| --- | ---: |
| Black-Scholes-Merton price | 2.14e-14 USD |
| Heston Fourier pricing | 1.33e-12 USD |
| European CRR, 2,048 steps | 0.00184 USD |
| American CRR vs. QuantLib finite differences | 0.00161 USD |
| Crank-Nicolson vs. the analytical price | 0.00207 USD |

The [reference report](results/quantlib-cpu.json) includes the contracts,
reference prices and Greek errors against QuantLib 1.44. The Monte Carlo
[experiment](results/monte-carlo-cpu.json) uses 32 seeds on a one-year call
under GBM. At the first tested budget that meets the median 95% half-width
target of **$0.10**, antithetic sampling with a fitted control variate uses
**12,288** payoff evaluations, including the pilot. Antithetic-only sampling
uses **131,072** at its first crossing. Plain Monte Carlo does not cross
the target at its largest tested budget of 65,536 evaluations.

![Median confidence half-width against payoff evaluations for plain, antithetic, and controlled sampling.](results/accuracy.svg)

Each antithetic pair is one statistical observation, not two independent
paths. The control is the discounted terminal stock price, whose expectation
is known. The slope is fitted on a separate pilot and kept fixed for
estimation. The report also records empirical interval coverage and RMSE;
the result is not a GPU benchmark or a claim about all contracts.

## Slate: A durable LSM store in Rust

Slate accepts byte keys and values. A transaction writes one length-checked,
CRC-protected WAL batch and syncs it before making the versions visible.
Memtable flushes create immutable sorted runs with checksummed blocks, a
required footer, a sparse in-memory index and a Bloom filter. Compaction
merges runs and keeps old versions and tombstones, so an existing snapshot
sees the same history before and after compaction.

The [storage tests](slate/tests/storage.rs) check a child process exiting
immediately after a durable commit, every byte cut within a 75-byte final
batch, corrupted records, same-key write conflicts, and recovery around
flush and compaction publication. The [local trace](results/slate-local.json)
replays the same 8,192 point reads before and after merging 16 runs. The
logical rows match after reopening. Observed p99 read time was
**55.7 µs before compaction, 12.1 µs after**. LevelDB 1.23 produced
the same read fingerprint and a **3.8 µs** p99 for the compacted comparison.
This is a single warm, serial trace. Both engines sync write batches, but
their caches and version retention differ. It is not a test of concurrent
or background compaction.

Slate has one process with a serialized writer and supports
[snapshot isolation](slate/README.md), not serializable transactions. It
does not yet include a block cache, background adaptive compaction,
replication, or time-based version reclamation.

## Reproduce

Use a C++20 compiler, Python 3.12 and Rust 1.89 or newer on macOS or Linux.

```sh
make test
python -m pip install QuantLib==1.44   # optional independent reference
make -s reference
make -s study
make -s storage-study SCRATCH="$(mktemp -d)"
python scripts/plot_accuracy.py | cmp - results/accuracy.svg
```

```sh
quote="$(build/risq analytic 100 100 1 0.03 0.01 0.25 call)"
dir="$(mktemp -d)"
cargo run --quiet --locked --manifest-path slate/Cargo.toml -- "$dir" put results/example "$quote"
cargo run --quiet --locked --manifest-path slate/Cargo.toml -- "$dir" get results/example
```

The inputs are synthetic. The pricing experiments do not cover volatility
surface calibration, portfolio risk, or CPU/GPU scaling yet. See the
[Slate notes](slate/README.md) for the LevelDB reproduction command and
why this comparison is limited.
