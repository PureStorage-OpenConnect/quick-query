#!/usr/bin/make -f

# Copyright 2026 Everpure
# SPDX-License-Identifier: Apache-2.0

# Makefile for other qq ("Quick Query") related tasks

SHELL := /bin/bash -e
PYTHON := python3

CURRENT_MAKEFILE_NAME := $(lastword $(MAKEFILE_LIST))
CURRENT_MAKEFILE      := $(abspath $(CURRENT_MAKEFILE_NAME))
QQ_TLD                := $(dir $(CURRENT_MAKEFILE))/../

.PHONY: setup install-rust-script add-license-headers

### Installations ###

setup: install-rust-script

# [rust-script - use rust to write scripts](https://rust-script.org/)
install-rust-script:
	# fix version to avoid breakage
	cargo install rust-script --version 0.35.0 --locked

### Importing grok patterns ###

.PHONY: fetch-grok-patterns import-grok-patterns generate-test-logs

# logstash-patterns-core (Apache-2.0) is fetched at a pinned commit (tag v4.3.4) and is not committed;
# only the signatures derived from it (tests/test_patterns/grok/) are committed
# NOTE: when bumping LPC_REF, also update the tag above, run `make import-grok-patterns`, and commit
#       the regenerated signatures along with tests/test_patterns/grok/NOTICE
LPC_REF            ?= f01f3f34cfab13a28b0822bdba33db41823cb1d8
LPC_DIR            ?= $(QQ_TLD)/build/third_party/logstash-patterns-core
GROK_PATTERNS_DIR  ?= $(QQ_TLD)/tests/test_patterns/grok
SAMPLE_LINES_FILE  ?= $(QQ_TLD)/tests/test_data/sample_lines.log
GENERATED_LOG_FILE ?= $(QQ_TLD)/tests/test_logs/generated.log
GENERATED_LOG_SIZE ?= 1000000

# downloads logstash-patterns-core into LPC_DIR (skipped if LPC_REF is already there)
fetch-grok-patterns:
	@if [ -f $(LPC_DIR)/.lpc_ref ] && [ "$$(cat $(LPC_DIR)/.lpc_ref)" = "$(LPC_REF)" ]; then \
		echo "logstash-patterns-core $(LPC_REF) found"; \
	else \
		rm -rf $(LPC_DIR) && mkdir -p $(LPC_DIR) && \
		wget -qO- https://codeload.github.com/logstash-plugins/logstash-patterns-core/tar.gz/$(LPC_REF) \
			| tar xz --strip-components=1 -C $(LPC_DIR) && \
		echo "$(LPC_REF)" > $(LPC_DIR)/.lpc_ref; \
	fi

# converts the grok patterns to QQ patterns (RON), and writes the curated sample lines
import-grok-patterns: fetch-grok-patterns
	$(PYTHON) ./grok_to_qq_patterns.py --lpc-dir $(LPC_DIR) --lpc-ref $(LPC_REF) \
		--output-dir $(GROK_PATTERNS_DIR) --sample-lines-file $(SAMPLE_LINES_FILE)

# synthesizes a large log file (not committed) from the curated sample lines, for perf runs
generate-test-logs:
	$(PYTHON) ./generate_test_logs.py --sample-lines-file $(SAMPLE_LINES_FILE) \
		--output-file $(GENERATED_LOG_FILE) --lines $(GENERATED_LOG_SIZE)

### Other random stuff ###

.PHONY: convert-qq-patterns-json-to-ron test-json-ron-convert-script test-ron-toml-convert-script

# this target doesn't work, as it requires you to provide arguments to the script. Just leaving it here for reference
convert-qq-patterns-json-to-ron:
	rust-script ./qq_patterns_json_to_ron.rs
	## Example (which you can uncomment, modify and use):
	# rust-script ./qq_patterns_json_to_ron.rs ../config/sample_patterns_file.json ../temp/sample_patterns_file.ron

# just for us to test the script is working properly through the unit test written within the script
test-json-ron-convert-script:
	rust-script --test ./qq_patterns_json_to_ron.rs

# just for us to test the script is working properly through the unit test written within the script
test-ron-toml-convert-script:
	rust-script --test ./qq_patterns_ron_to_toml.rs

# WARNING: The `qq_patterns_json_to_ron.rs` SCRIPT MUST BE KEPT "UP-TO-DATE" I.E. IN SYNC WITH THE CONFIGURATION
# USED BY QQ ITSELF. (`src/configs.rs` at the time of writing this comment)

# adds the copyright/SPDX header to all commentable tracked/untracked files (idempotent)
# the script works on paths relative to the repo root, so we run it from there
add-license-headers:
	cd $(QQ_TLD) && ./tasks/add_license_headers.sh
