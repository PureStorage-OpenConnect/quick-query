# Grok derived test signatures

> This is the only part of this project created entirely by AI agents, as the original log files being used were internal to Everpure, and confidential.

The `*.ron` files in this directory are QQ pattern files (one per grok pattern file) that are generated from the `patterns/ecs-v1` grok patterns of [logstash-patterns-core](https://github.com/logstash-plugins/logstash-patterns-core) (Apache License 2.0, see `NOTICE`). The `example`s and `tests/test_data/sample_lines.log` are taken from the spec files of logstash-patterns-core, with IP addresses, domains, e-mail addresses and host names replaced by documentation values.

We use them as a large, realistic signature set for tests (see `src/config/tests.rs`, which checks that every signature compiles with PCRE and Hyperscan and matches its own `example`) and for perf runs.

## Regenerating

```bash
make -C tasks import-grok-patterns
```

This downloads logstash-patterns-core into `build/third_party/`, and runs `tasks/grok_to_qq_patterns.py`, which:

- expands the grok references (`%{NAME:field:type}`) into named capture groups (`[source][address]` becomes `source_address`), with `:int`/`:float` captures mapped to `int`/`double`, and `TIMESTAMP_ISO8601`, `SYSLOGTIMESTAMP`, `HTTPDATE` captures mapped to `timestamp_iso`, `timestamp_syslog`, `timestamp_clf`
- makes the regexes Hyperscan compatible:
  - lookarounds are dropped
  - atomic groups become non-capturing groups
  - large bounded repeats become unbounded
- generates variants of line-level patterns (each top-level alternative, and each value of a closed set like log levels, HTTP methods or HTTP status classes), and standalone "extract" signatures for building-block patterns (like `IPV4`, `UUID`, `MAC`)

The output is deterministic, so regenerating must not produce a diff.

> WARNING: don't edit the `*.ron` files by hand. `make import-grok-patterns` deletes and rewrites all of them, so fix things in `tasks/grok_to_qq_patterns.py` instead.

To synthesize a large log file from the sample lines (written to the gitignored `tests/test_logs/generated.log`):

```bash
make -C tasks generate-test-logs
```
