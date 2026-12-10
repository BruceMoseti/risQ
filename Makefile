PYTHON ?= python3
CXXFLAGS ?= -O3 -std=c++20 -Wall -Wextra -Wpedantic

.PHONY: test pricing reference study storage-study

build:
	mkdir -p build

build/risq: pricing/main.cpp pricing/models.hpp | build
	$(CXX) $(CXXFLAGS) pricing/main.cpp -o $@

pricing: build/risq

reference: pricing
	$(PYTHON) scripts/validate.py

study: pricing
	$(PYTHON) scripts/accuracy.py

test: pricing
	$(PYTHON) -m unittest discover -s scripts -p 'test_*.py'
	cargo test --locked --manifest-path slate/Cargo.toml

storage-study:
	cargo run --quiet --release --locked --manifest-path slate/Cargo.toml --example mixed -- "$(SCRATCH)"
