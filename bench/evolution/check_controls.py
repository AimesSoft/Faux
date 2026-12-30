"""Exercise summary.py against a real timing/count pair, including inconsistent measurements."""
import argparse
from copy import deepcopy
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory


def encode(rows):
    return "".join(json.dumps(row) + "\n" for row in rows)


def verify(timed, counted, counts, error=None):
    counts.write_text(encode(counted))
    result = subprocess.run(
        [sys.executable, "-B", str(Path(__file__).with_name("summary.py")),
         "--require-fixed", "--counts", str(counts)],
        input=encode(timed), capture_output=True, text=True,
    )
    if error is None:
        result.check_returncode()
    elif result.returncode == 0 or error not in result.stderr:
        raise AssertionError(f"expected {error!r}, got {result.stderr!r}")


def check(timed, counted, counts):
    verify(timed, counted, counts)
    controls = [i for i, row in enumerate(counted) if "plain" in row]
    first, second = controls
    for removed in ([first], controls):
        verify(timed, [row for i, row in enumerate(counted) if i not in removed],
               counts, "inconsistent fixed")
    for field, value in (("result", None), ("version", "other"), ("input", [])):
        changed = deepcopy(counted)
        changed[second][field] = value
        verify(timed, changed, counts, "inconsistent fixed")
    for mode in ("plain", "unchanged"):
        for field in ("ops", "to_vm", "to_native", "to_jit", "to_aot"):
            changed = deepcopy(counted)
            changed[first][mode][field] = 1
            verify(timed, changed, counts, "entered another backend")
    for mode, field, value, error in [
        ("plain", "tabled", 1, "invalid fixed"),
        ("plain", "guarded", 1, "invalid native"),
        ("plain", "table_bridges", 1, "invalid fixed"),
        ("unchanged", "tabled", 0, "invalid fixed"),
        ("unchanged", "table_bridges", 0, "invalid fixed"),
        ("unchanged", "closed", 0, "invalid native"),
        ("plain", "image_bytes", 0, "invalid native"),
        ("unchanged", "image_bytes", 1, None),
        ("unchanged", "tabled", counted[first]["controls"]["unchanged"]["tabled"] + 1,
         "disagree on unchanged candidates"),
    ]:
        changed = deepcopy(counted)
        for i in controls:
            changed[i]["controls"][mode][field] = value
        verify(timed, changed, counts, error)
    legacy = deepcopy(counted)
    for i in controls:
        del legacy[i]["controls"]
    verify(timed, legacy, counts, "inconsistent fixed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("timings", type=argparse.FileType("r"))
    parser.add_argument("counts", type=argparse.FileType("r"))
    args = parser.parse_args()
    with TemporaryDirectory() as directory:
        check(list(map(json.loads, args.timings)), list(map(json.loads, args.counts)),
              Path(directory) / "counts.jsonl")
