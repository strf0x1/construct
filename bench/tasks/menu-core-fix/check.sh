#!/usr/bin/env bash
# Every menu-* task shares this scorer (bench/menu/score.py), picked by the
# task's `task` var; it reads the work dir and the Abacus server's state.
exec "${BENCH_PYTHON:-python3}" "$(dirname "$0")/../../menu/score.py"
