#!/usr/bin/env python3

# Copyright 2026 Everpure
# SPDX-License-Identifier: Apache-2.0

# synthesizes a large log file (for perf / large-input runs) by repeating the curated sample lines
# (tests/test_data/sample_lines.log) with randomized IPv4 addresses (RFC 5737 ranges) and numbers.
# the output is deterministic for a given seed, and is not meant to be committed.
#
# usage: make -C tasks generate-test-logs [GENERATED_LOG_SIZE=<lines>]

import argparse
import os
import random
import re

IPV4_RE = re.compile(r"(?<![0-9.])(?:192\.0\.2|198\.51\.100|203\.0\.113)\.[0-9]{1,3}(?![0-9])")
# only numbers that are not part of timestamps, IPs, versions or identifiers are randomized
NUMBER_RE = re.compile(r"(?<=[ =\[(#])[0-9]{2,9}(?=[ \]),;]|$)")
# numbers following a month name are days of a timestamp
MONTH_DAY_RE = re.compile(r"(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) +$")
DOCUMENTATION_NETWORKS = ["192.0.2", "198.51.100", "203.0.113"]


def randomize_line(line, rng):
    line = IPV4_RE.sub(
        lambda _: f"{rng.choice(DOCUMENTATION_NETWORKS)}.{rng.randint(1, 254)}", line)

    def number(match):
        if MONTH_DAY_RE.search(match.string[max(0, match.start() - 5):match.start()]):
            return match.group(0)
        digits = len(match.group(0))
        return str(rng.randint(10 ** (digits - 1), 10 ** digits - 1))

    return NUMBER_RE.sub(number, line)


def main():
    parser = argparse.ArgumentParser(description="generate a large log file from sample lines")
    parser.add_argument("--sample-lines-file", required=True)
    parser.add_argument("--output-file", required=True)
    parser.add_argument("--lines", type=int, default=1000000, help="number of lines to generate")
    parser.add_argument("--seed", type=int, default=0)
    args = parser.parse_args()

    with open(args.sample_lines_file, encoding="utf-8") as f:
        sample_lines = [line.rstrip("\n") for line in f if line.strip()]

    rng = random.Random(args.seed)
    os.makedirs(os.path.dirname(os.path.abspath(args.output_file)), exist_ok=True)
    with open(args.output_file, "w", encoding="utf-8") as f:
        for _ in range(args.lines):
            f.write(randomize_line(rng.choice(sample_lines), rng) + "\n")
    print(f"{args.lines} lines written to {args.output_file}")


if __name__ == "__main__":
    main()
