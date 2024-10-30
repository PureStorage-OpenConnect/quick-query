#!/usr/bin/make -f

# Copyright 2026 Everpure
# SPDX-License-Identifier: Apache-2.0

CURRENT_MAKEFILE_NAME := $(lastword $(MAKEFILE_LIST))
CURRENT_MAKEFILE      := $(abspath $(CURRENT_MAKEFILE_NAME))
QQ_TLD                := $(dir $(CURRENT_MAKEFILE))

# `.config` can be used to override this Makefile; not committed to git
-include $(QQ_TLD)/.config

# you can do: `SHOPTS = systemd-run --user --scope -p CPUQuota=1500% -p MemoryHigh=2.5G -p MemoryMax=3G`
# to control memory and cpu usage of the shell commands run by make (cargo can run away on fast machines)
SHELL := $(SHOPTS) /bin/bash
.SHELLFLAGS := -ec

# The following variables can be overridden by setting them in the environment
# so that you can build the project in a different directory
TARGET_DIR      ?= $(QQ_TLD)/target
BUILD_DIR       ?= $(QQ_TLD)/build/qq/
INSTALL_DIR     ?= $(QQ_TLD)/build
CONFIG_DIR      ?= $(QQ_TLD)/config
TEMP_DIR        ?= $(QQ_TLD)/temp

QQ_TPC_SRC      := $(BUILD_DIR)/third_party
QQ_STAGING_USR  := $(BUILD_DIR)/staging
QQ_TPC_PKG_PATH := $(QQ_STAGING_USR)/lib/pkgconfig:$(QQ_STAGING_USR)/lib/x86_64-linux-gnu/pkgconfig
ARTIFACTS_DIR   := $(BUILD_DIR)/artifacts

MKDIR   := mkdir -p
RM	    := rm -rf
TIME    := /usr/bin/time -vvv
PYTHON3 := python3
FLBBIN  := /opt/fluent-bit/bin/fluent-bit

.DEFAULT_GOAL := install

### QQ setup targets ###

.PHONY: setup setup-metrics-observer setup-protoc setup-rust setup-flb \
	setup-cargo-llvm-cov setup-cargo-insta setup-cargo-nextest \
	setup-heaptrack setup-flamegraph setup-bytehound

# minimum supported Rust version
MSRV       := $(shell cat $(QQ_TLD)/Cargo.toml | grep "rust-version = " | cut -d"\"" -f2)
CARGO_BINS := $(HOME)/.cargo/bin

export PATH            := $(PATH):$(CARGO_BINS):$(HOME)/.local/bin:$(INSTALL_DIR)/bin
export PKG_CONFIG_PATH := $(QQ_TPC_PKG_PATH)

setup-protoc:
	@protoc --version > /dev/null && dpkg -s libprotobuf-dev > /dev/null || ( \
		echo "protoc not found. Installing..." && \
		sudo apt update && \
		sudo apt install -y protobuf-compiler libprotobuf-dev || \
		echo "Failed to install protoc" \
	) && \
		echo "protoc version $$(protoc --version) found"

setup-rust:
	@[[ $$(rustc --version | awk '{print $$2}') > "$(MSRV)" ]] || ( \
		echo "rustc version greater than $(MSRV) not found. Installing..." && \
		curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y && \
		rustup update stable \
	) && \
		echo "Rust version $$(rustc --version | awk '{print $$2}') found"

# cargo-insta is used for snapshot based testing
# https://insta.rs/docs/quickstart/
setup-cargo-insta: setup-rust
	@cargo insta --version > /dev/null 2>&1 || (\
		echo "cargo insta not found. Installing..." && \
		curl -LsSf https://insta.rs/install.sh | sh \
	) && \
		echo "cargo insta version $$(cargo insta --version | awk '{print $$2}') found"

# nexte.st is a next-gen testing framework for Rust
# https://nexte.st/
setup-cargo-nextest: setup-rust
	@cargo nextest --version > /dev/null 2>&1 || (\
		echo "nexte.st not found. Installing..." && \
		curl -LsSf https://get.nexte.st/latest/linux | sudo tar zxf - -C $${CARGO_HOME:-~/.cargo}/bin \
	) && \
		echo "nexte.st version $$(cargo nextest --version | awk '{print $$2}') found"

# cargo-llvm-cov is used to provide line, function and branch coverage
# https://crates.io/crates/cargo-llvm-cov
setup-cargo-llvm-cov: setup-rust
	@cargo llvm-cov --version > /dev/null 2>&1 || (\
		echo "cargo llvm-cov not found. Installing..." && \
		curl --proto '=https' --tlsv1.2 -fsSL https://github.com/taiki-e/cargo-llvm-cov/releases/latest/download/cargo-llvm-cov-$(shell rustc -vV | grep '^host:' | cut -d' ' -f2).tar.gz | \
			sudo tar xzf - -C $${CARGO_HOME:-~/.cargo}/bin \
	) && \
		echo "cargo llvm-cov version $$(cargo llvm-cov --version | awk '{print $$2}') found"

setup-metrics-observer: setup-rust
	# for local install and test
	# cargo install --root $(INSTALL_DIR) metrics-observer --locked --path ?
	cargo install --force --locked metrics-observer

setup-flb:
	@echo "Installing fluent-bit"
	curl https://raw.githubusercontent.com/fluent/fluent-bit/master/install.sh | sh

setup: setup-metrics-observer setup-protoc setup-rust setup-flb

setup-heaptrack:
	@echo "Installing heaptrack"
	sudo apt install -y heaptrack

setup-flamegraph:
	@echo "Installing flamegraph"
	cargo install --force --locked flamegraph

setup-perf:
	@echo "Installing perf"
	sudo apt install linux-tools-common linux-tools-generic linux-tools-$(shell uname -r)

setup-bytehound:
	@echo "Installing bytehound"
	mkdir -p $(INSTALL_DIR)/bin
	mkdir -p $(INSTALL_DIR)/lib
	# we use a separate build directory to avoid having to recompile bytehound
	# completely every time we run this target. Though, for release mode, I think
	# cargo recompiles bytehound completely
	mkdir -p $(BUILD_DIR)/bytehound_target/
	cd $(BUILD_DIR) && rm -rf bytehound && git clone --depth 1 --branch master \
		--single-branch https://github.com/koute/bytehound.git
	cd $(BUILD_DIR)/bytehound && \
		cargo build --release --locked -p bytehound-preload \
			--target-dir $(BUILD_DIR)/bytehound_target/ && \
		cargo build --release --locked -p bytehound-cli \
			--target-dir $(BUILD_DIR)/bytehound_target/ && \
		cp $(BUILD_DIR)/bytehound_target/release/libbytehound.so $(INSTALL_DIR)/lib/ && \
		cp $(BUILD_DIR)/bytehound_target/release/bytehound $(INSTALL_DIR)/bin/


### QQ Build targets ###

.PHONY: install build-release build-dev test install-tcp-client \
	artifact-debug artifact-release artifacts

#### QQ dependencies ####

QQ_HYPERSCAN_VER := 5.4.2
QQ_BOOST_VER     := 1_84_0

QQ_HYPERSCAN_SRC := hyperscan-$(QQ_HYPERSCAN_VER)
QQ_BOOST_SRC     := boost_$(QQ_BOOST_VER)

QQ_HYPERSCAN_DEPS := ragel

# we download the sources from upstream (they're not redistributed with QQ)
# - Hyperscan (BSD-3-Clause), refer https://github.com/intel/hyperscan
# - Boost (BSL-1.0), refer https://www.boost.org/
QQ_HYPERSCAN_URL    ?= https://github.com/intel/hyperscan/archive/refs/tags/v$(QQ_HYPERSCAN_VER).tar.gz
QQ_BOOST_URL        ?= https://archives.boost.io/release/$(subst _,.,$(QQ_BOOST_VER))/source/$(QQ_BOOST_SRC).tar.gz
# set to an empty value to skip the checksum verification
# WARNING: these MUST be updated when bumping QQ_HYPERSCAN_VER / QQ_BOOST_VER, or the download
#          will fail the checksum verification
QQ_HYPERSCAN_SHA256 ?= 32b0f24b3113bbc46b6bfaa05cf7cf45840b6b59333d078cc1f624e4c40b2b99
QQ_BOOST_SHA256     ?= a5800f405508f5df8114558ca9855d2640a2de8f0445f051fa1c7c3383045724

$(QQ_TPC_SRC)/src/$(QQ_HYPERSCAN_SRC): QQ_TPC_URL    = $(QQ_HYPERSCAN_URL)
$(QQ_TPC_SRC)/src/$(QQ_HYPERSCAN_SRC): QQ_TPC_SHA256 = $(QQ_HYPERSCAN_SHA256)
$(QQ_TPC_SRC)/src/$(QQ_BOOST_SRC):     QQ_TPC_URL    = $(QQ_BOOST_URL)
$(QQ_TPC_SRC)/src/$(QQ_BOOST_SRC):     QQ_TPC_SHA256 = $(QQ_BOOST_SHA256)

$(QQ_TPC_SRC)/src/%:
	$(MKDIR) $(dir $@)
	wget -q -O $@.tar.gz $(QQ_TPC_URL)
	@if [ -n "$(QQ_TPC_SHA256)" ]; then \
		echo "$(QQ_TPC_SHA256)  $@.tar.gz" | sha256sum -c -; \
	fi
	tar xf $@.tar.gz -C $(dir $@)/

$(QQ_TPC_SRC)/hyperscan.staged: $(patsubst %,$(QQ_TPC_SRC)/src/%,$(QQ_BOOST_SRC) $(QQ_HYPERSCAN_SRC))
	$(MKDIR) -p $(QQ_TPC_SRC)/src/$(QQ_HYPERSCAN_SRC)/build
	sudo apt install $(QQ_HYPERSCAN_DEPS) -y
	cd $(QQ_TPC_SRC)/src/$(QQ_HYPERSCAN_SRC)/build; \
		cmake -G"Unix Makefiles" \
			-DCMAKE_INSTALL_PREFIX=$(QQ_STAGING_USR) -DBUILD_STATIC_AND_SHARED=on \
			-DBOOST_ROOT=$(QQ_TPC_SRC)/src/$(QQ_BOOST_SRC) ../ && \
		$(MAKE) && \
		$(MAKE) install
	touch $@

qq-deps-staged := $(patsubst %,$(QQ_TPC_SRC)/%.staged,hyperscan)

#### QQ build, test and package ####

CARGO_PROFILE ?= optimized-dev

# includes QQ, FLB configs and patterns
ARTIFACT_DELIVERABLES ?= $(CONFIG_DIR)/example_run_config.ron
# you can set this to a suffix for the artifact name, like ".custom"
ARTIFACT_NAME_APPEND  ?= ""

$(INSTALL_DIR)/bin/qq: $(qq-deps-staged) setup-rust setup-protoc
	@cargo install --locked --force --target-dir $(TARGET_DIR) --path $(QQ_TLD) \
		--root $(INSTALL_DIR) --bin qq --profile $(CARGO_PROFILE)

$(TARGET_DIR)/debug/qq: $(qq-deps-staged) setup-rust setup-protoc
	@cargo build --locked --target-dir $(TARGET_DIR) --profile dev --bin qq

$(TARGET_DIR)/optimized-dev/qq: $(qq-deps-staged) setup-rust setup-protoc
	@cargo build --locked --target-dir $(TARGET_DIR) --profile optimized-dev --bin qq

$(TARGET_DIR)/release/qq: $(qq-deps-staged) setup-rust setup-protoc
	@cargo build --locked --target-dir $(TARGET_DIR) --profile release --bin qq

# Update all dependencies in Cargo.lock to their latest versions, 
# based on rules specified in Cargo.toml
deps-update:
	@cargo update
	# TODO: this should also check for boost and hyperscan update

fmt:
	@cargo fmt --manifest-path $(QQ_TLD)/Cargo.toml --all -- --check

clippy:
	@cargo clippy --locked --target-dir $(TARGET_DIR) --profile $(CARGO_PROFILE) --all-targets \
		--manifest-path $(QQ_TLD)/Cargo.toml

check-%:
	@cargo check --locked --target-dir $(TARGET_DIR) --profile $(subst check-,, $@) --all-targets \
		--manifest-path $(QQ_TLD)/Cargo.toml

check-dev:
check-optimized-dev:
check-release:

check: check-$(CARGO_PROFILE)

build-release: $(TARGET_DIR)/release/qq

build-dev: $(TARGET_DIR)/debug/qq

build-optimized-dev: $(TARGET_DIR)/optimized-dev/qq

build: build-$(CARGO_PROFILE)

install: $(INSTALL_DIR)/bin/qq

$(INSTALL_DIR)/bin/tcp-client: $(qq-deps-staged) setup-rust setup-protoc
	@cargo install --locked --force --target-dir $(TARGET_DIR) --path $(QQ_TLD) \
		--root $(INSTALL_DIR) --bin tcp-client --profile $(CARGO_PROFILE)

install-tcp-client: $(INSTALL_DIR)/bin/tcp-client

clean-%:
	@echo "running cargo clean for profile: $(subst clean-,, $@)"
	@cargo clean --locked --target-dir $(TARGET_DIR) --profile $(subst clean-,, $@)

clean-dev:
clean-optimized-dev:
clean-release:

# cleans currently active profile
clean: clean-$(CARGO_PROFILE)

# cleans all profiles
clean-all:
	@echo "running cargo clean for all profiles"
	@cargo clean --locked --target-dir $(TARGET_DIR)

test: setup-cargo-nextest
	# cargo nextest run --target-dir $(TARGET_DIR) --manifest-path $(QQ_TLD)/Cargo.toml \
	# 	 --locked --cargo-profile dev --no-capture overall_sample_test
	# cargo nextest run --target-dir $(TARGET_DIR) --manifest-path $(QQ_TLD)/Cargo.toml \
	# 	 --locked --cargo-profile dev --lib
	# cargo nextest run --target-dir $(TARGET_DIR) --manifest-path $(QQ_TLD)/Cargo.toml \
	# 	 --locked --cargo-profile dev --bin qq
	cargo nextest run --target-dir $(TARGET_DIR) --manifest-path $(QQ_TLD)/Cargo.toml \
		 --locked --cargo-profile dev
	# cargo test --target-dir $(TARGET_DIR) --manifest-path $(QQ_TLD)/Cargo.toml \
	# 	 --locked --profile dev overall_sample_test -- --show-output

test-list: setup-cargo-nextest
	cargo nextest list --target-dir $(TARGET_DIR) --manifest-path $(QQ_TLD)/Cargo.toml \
		 --locked --cargo-profile dev --lib --bin qq

# this requires setup-cargo-insta to have been run
# this requires setup-cargo-nextest to have been run
test-insta-review: setup-cargo-insta
	cargo insta review

# this requires setup-cargo-llvm-cov to have been run
# NOTE: install Coverage Gutters VSCode extension, to view
# coverage in files in VSCode:
# https://marketplace.visualstudio.com/items?itemName=ryanluker.vscode-coverage-gutters
test-coverage: setup-cargo-llvm-cov
	echo "not implemented"

artifact-debug: $(TARGET_DIR)/debug/qq
	$(RM) $(ARTIFACTS_DIR)/debug
	$(MKDIR) $(ARTIFACTS_DIR)/debug
	cp $(TARGET_DIR)/debug/qq $(ARTIFACTS_DIR)/debug/qq-debug
	for file in $(ARTIFACT_DELIVERABLES); do \
		cp -r $$file $(ARTIFACTS_DIR)/debug/; \
	done
	@export QQ_VERSION=$(shell $(TARGET_DIR)/debug/qq --version | cut -d" " -f2) && \
	export QQ_DEBUG_NAME=qq-$${QQ_VERSION}-debug$(ARTIFACT_NAME_APPEND) && \
	rm -f $(INSTALL_DIR)/$${QQ_DEBUG_NAME}.tar.gz && \
	tar -czf $(INSTALL_DIR)/$${QQ_DEBUG_NAME}.tar.gz -C $(ARTIFACTS_DIR)/debug . && \
	echo -e "Debug artifacts created: \n $(INSTALL_DIR)/$${QQ_DEBUG_NAME}.tar.gz"

artifact-release: $(TARGET_DIR)/release/qq
	$(RM) $(ARTIFACTS_DIR)/release
	$(MKDIR) $(ARTIFACTS_DIR)/release
	cp $(TARGET_DIR)/release/qq $(ARTIFACTS_DIR)/release/qq
	for file in $(ARTIFACT_DELIVERABLES); do \
		cp -r $$file $(ARTIFACTS_DIR)/release/; \
	done
	@export QQ_VERSION=$(shell $(TARGET_DIR)/release/qq --version | cut -d" " -f2) && \
	export QQ_REL_NAME=qq-$${QQ_VERSION}$(ARTIFACT_NAME_APPEND) && \
	rm -f $(INSTALL_DIR)/$${QQ_REL_NAME}.tar.gz && \
	tar -czf $(INSTALL_DIR)/$${QQ_REL_NAME}.tar.gz -C $(ARTIFACTS_DIR)/release . && \
	echo -e "Release artifacts created: \n $(INSTALL_DIR)/$${QQ_REL_NAME}.tar.gz"

artifacts: artifact-debug artifact-release


### QQ Run Targets ### - These are development targets, so care should be taken when using them
# - make sure you've built the relevant binaries before running these targets

.PHONY: run installrun run-tcp-client run-flb run-metrics-observer

QQ_TEST_CONFIG               ?= $(CONFIG_DIR)/example_run_config.ron
FLB_CONFIG_FILE              ?= $(CONFIG_DIR)/flb1.conf
TCP_CLIENT_PORT              ?= 8181
QQ_SOCKET_PATH               ?= /tmp/qq-123
METRICS_OBSERVER_PORT        ?= 8125
LOG_LEVEL                    ?= info
TCP_CLIENT_TIMES_TO_TRANSMIT ?= 1

QQ_LOG_FILE     ?= $(TEMP_DIR)/qq.log

# used by run installrun run-tcp-client
export RUST_LOG := $(LOG_LEVEL)

installrun: $(INSTALL_DIR)/bin/qq
	$(TIME) $(INSTALL_DIR)/bin/qq -c $(QQ_TEST_CONFIG)

QQ_RUN_BIN ?= $(INSTALL_DIR)/bin/qq

# run QQ
# use Ctrl+C to stop 
run:
	$(TIME) $(QQ_RUN_BIN) -c $(QQ_TEST_CONFIG)
	# $(TIME) $(QQ_RUN_BIN) -c $(QQ_TEST_CONFIG) > $(QQ_LOG_FILE) 2>&1

run-fixed-cores:
	numactl --physcpubind=+12 $(TIME) $(QQ_RUN_BIN) -c $(QQ_TEST_CONFIG)

run-tcp-client:
	TIMES_TO_TRANSMIT=$(TCP_CLIENT_TIMES_TO_TRANSMIT) \
		$(INSTALL_DIR)/bin/tcp-client -p $(TCP_CLIENT_PORT) $(FILES)

run-cat-files-stdin:
	cat $(FILES) | $(TIME) $(QQ_RUN_BIN) -c $(QQ_TEST_CONFIG)

run-cat-files-stdin-fixed-cores:
	cat $(FILES) | numactl --physcpubind=+12 $(TIME) $(QQ_RUN_BIN) -c $(QQ_TEST_CONFIG)

# this command connects to the socket (as a client) and transmits the files
run-transmit-uds-client:
	cat $(FILES) | nc -U -N $(QQ_SOCKET_PATH)

# this command creates a server for QQ to connect to, transmits files (stops after 1 connection)
run-transmit-uds-server:
	cat $(FILES) | nc -l -U -N $(QQ_SOCKET_PATH)

run-transmit-tcp:
	cat $(FILES) | nc -N localhost $(TCP_CLIENT_PORT)

run-flb:
	$(FLBBIN) -c $(FLB_CONFIG_FILE)

# stop with `q`
run-metrics-observer:
	$(INSTALL_DIR)/bin/metrics-observer localhost:$(METRICS_OBSERVER_PORT)


### QQ test, debug and profiling targets ###

.PHONY: profile-heaptrack profile-flamegraph view-flamegraph \
	profile-bytehound strip-bytehound view-bytehound gdb

GDB_COMMANDS_FILE             ?= $(QQ_TLD)/qq.gdb
BYTEHOUND_SERVER              ?= 0.0.0.0
BYTEHOUND_PORT                ?= 8126
FLAMEGRAPH_PORT               ?= 8000
MEMORY_PROFILER_OUTPUT_NAME   ?= bytehound-memprofile-qq
MEMORY_PROFILER_STRIPPED_FILE ?= $(TEMP_DIR)/$(MEMORY_PROFILER_OUTPUT_NAME)-stripped.dat

HEAPTRACK_OUT     ?= $(TEMP_DIR)/heaptrack.out
FLAMEGRAPH_OUT    ?= $(TEMP_DIR)/flamegraph.svg

# bytehound env vars
export MEMORY_PROFILER_LOG    ?= warn
export MEMORY_PROFILER_OUTPUT ?= $(TEMP_DIR)/$(MEMORY_PROFILER_OUTPUT_NAME).dat

# heap memory profiling
# - run `make setup-heaptrack` to install heaptrack
# - set `CARGO_PROFILE` and then run `make install`
profile-heaptrack:
	$(TIME) heaptrack -o $(HEAPTRACK_OUT) $(QQ_RUN_BIN) -c $(QQ_TEST_CONFIG)

# CPU profiling
# refer https://github.com/flamegraph-rs/flamegraph for more relevant commands
# - run `make setup-flamegraph` to install `flamegraph`
# - run `make setup-perf` to install `perf`
# - make sure you've resolve the issue with:
#   https://github.com/flamegraph-rs/flamegraph/issues/74#issuecomment-2089218416
#   OR use release build profiling instead
# - run `make build-dev` before running this target
# NOTE: exporter variables in this Makefile,like RUST_LOG, don't seem to be
#       inherited by QQ, when run under flamegraph
# NOTE: running with `dev` profile isn't working as expected (too slow, not responsive),
#       which is why we use `optimized-dev` profile
profile-flamegraph:
	# flamegraph --root -o $(FLAMEGRAPH_OUT) -- numactl --physcpubind=+11 $(TARGET_DIR)/debug/qq -c $(QQ_TEST_CONFIG)
	# flamegraph --root -o $(FLAMEGRAPH_OUT) -- numactl --physcpubind=+11 $(TARGET_DIR)/optimized-dev/qq -c $(QQ_TEST_CONFIG)
	flamegraph --root -o $(FLAMEGRAPH_OUT) -- $(TARGET_DIR)/optimized-dev/qq -c $(QQ_TEST_CONFIG)

# starts a server to view the flamegraph file in your browser
view-flamegraph:
	$(PYTHON3) -m http.server $(FLAMEGRAPH_PORT) --directory $(dir $(FLAMEGRAPH_OUT))

# overall memory profiling (stack + heap)
# refer https://github.com/koute/bytehound
# - run `make setup-bytehound` to install bytehound
# - set `CARGO_PROFILE` and then run `make install`
profile-bytehound:
	LD_PRELOAD=$(INSTALL_DIR)/lib/libbytehound.so $(QQ_RUN_BIN) -c $(QQ_TEST_CONFIG)

# this is needed when the bytehound output is too large
strip-bytehound:
	bytehound strip --threshold 60 -o $(STRIPPED_DAT) $(MEMORY_PROFILER_OUTPUT)

# launch the server for the bytehound GUI
view-bytehound:
	bytehound server -p $(BYTEHOUND_PORT) -i $(BYTEHOUND_SERVER) $(MEMORY_PROFILER_OUTPUT)

# run `make build-debug` before running this target
gdb:
	gdb -x $(GDB_COMMANDS_FILE) --args $(TARGET_DIR)/debug/qq -c $(QQ_TEST_CONFIG)


### Misc targets ###

.PHONY: env view-env

# puts you in an interactive shell with all the environment variables set
env:
	bash

view-env:
	@echo "Set PATH=\$$PATH:$(INSTALL_DIR)/bin to use the installed binaries"
	@echo ""
	@echo "PATH: $(PATH)"
	@echo "PKG_CONFIG_PATH: $(PKG_CONFIG_PATH)"
	@echo "RUST_LOG: $(RUST_LOG)"
	@echo "CARGO_PROFILE: $(CARGO_PROFILE)"
	@echo "QQ_TLD: $(QQ_TLD)"
	@echo ""
	@echo "BUILD_DIR: $(BUILD_DIR)"
	@echo "INSTALL_DIR: $(INSTALL_DIR)"
	@echo "TARGET_DIR: $(TARGET_DIR)"
	@echo "TEMP_DIR: $(TEMP_DIR)"
	@echo ""
	@echo "BYTEHOUND_MEMORY_PROFILER_LOG: $(MEMORY_PROFILER_LOG)"
	@echo "BYTEHOUND_MEMORY_PROFILER_OUTPUT: $(MEMORY_PROFILER_OUTPUT)"
