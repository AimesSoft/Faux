"""Read one complete evolution_cost JSONL stream, keeping the model separate from timing."""
import argparse
import json
import sys
from statistics import mean, median

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--counts", type=argparse.FileType("r"),
                    help="read actual operation and boundary counts from a matching instrumented run")
parser.add_argument("--clock", choices=("wall", "thread"), default="wall",
                    help="use wall time or the execution thread's CPU time for steady-state samples")
options = parser.parse_args()
rows = list(map(json.loads, sys.stdin))
samples = [row for row in rows if "entry" in row]


def check_samples(rows):
    """Reject mixed versions, incomplete intervals or inconsistent summaries."""
    version = rows[0]["version"]
    for row in rows:
        if "edit" in row:
            version = row["version"]
        if row["version"] != version:
            raise ValueError(f"unexpected version for {row.get('entry', 'publication')}")
        if "entry" not in row:
            continue
        series = ("plain", "unchanged") if "plain" in row else ("aot", "interp", "jit")
        intervals = []
        cpu = []
        for mode in series:
            data = row[mode]
            spans = data["intervals_ns"]
            ns = [duration / row["repeat"] for _, duration in spans]
            if (len(spans) != row["rounds"] or min(ns) <= 0
                    or [min(ns), median(ns), max(ns)] != [data["min"], data["ns"], data["max"]]):
                raise ValueError(f"bad timing data for {row['entry']} {mode}")
            intervals.extend((start, duration) for start, duration in spans)
            if "thread_intervals_ns" in data:
                spans = data["thread_intervals_ns"]
                if len(spans) != row["rounds"] or any(duration <= 0 for _, duration in spans):
                    raise ValueError(f"bad thread timing for {row['entry']} {mode}")
                cpu.extend(spans)
        if (cpu or options.clock == "thread") and len(cpu) != len(intervals):
            raise ValueError(f"incomplete thread timing for {row['entry']}")
        for group in (intervals, cpu):
            end = 0
            for start, duration in sorted(group):
                if start < end:
                    raise ValueError(f"overlap in {row['entry']}")
                end = start + duration


def attach_counts(timed, measured):
    """Attach counters only when both builds selected the same program and implementations."""
    fields = ("version", "edit", "prepare", "restart", "reused", "inlined", "compiled", "bytecode",
              "rejected", "entry", "input", "result", "rounds", "repeat", "warmup")
    for a, b in zip(timed, measured, strict=True):
        for key in fields:
            if a.get(key) != b.get(key):
                raise ValueError(f"timings and counts disagree on {key} for {a.get('entry', 'publication')}")
        if "entry" not in a:
            continue
        if a["instrumented"] or not b["instrumented"]:
            raise ValueError("expected uninstrumented timings on stdin and instrumented data in --counts")
        modes = ("plain", "unchanged") if "plain" in a else ("aot", "interp", "jit")
        for mode in modes:
            for key in ("ops", "to_vm", "to_native", "to_jit", "to_aot"):
                a[mode][key] = b[mode][key]
            if mode != "interp" and a[mode]["ops"]:
                raise ValueError(f"unexpected VM operations for {mode}")


check_samples(rows)
if options.counts:
    counted = list(map(json.loads, options.counts))
    check_samples(counted)
    attach_counts(rows, counted)
elif any(not row.get("instrumented", True) for row in samples):
    parser.error("timings without instrumentation require --counts")


def time(row, mode):
    if options.clock == "thread":
        return median(duration for _, duration in row[mode]["thread_intervals_ns"]) / row["repeat"]
    return row[mode]["ns"]


def boundaries(row, mode):
    directions = {"jit": ("to_jit", "to_aot"), "interp": ("to_vm", "to_native")}
    return sum(row[mode][edge] for edge in directions[mode])


def overhead(row, mode):
    return (time(row, mode) - time(row, "aot")) / boundaries(row, mode)


zero, full = sorted((row for row in samples if row["entry"] == "kernel"), key=lambda r: r["input"][1])
empty, = [row for row in samples if row["entry"] == "empty"]
iterations = full["input"][1]
modes = ("aot", "interp", "jit")
increment = {mode: (time(full, mode) - time(zero, mode)) / iterations for mode in modes}
c = {mode: overhead(empty, mode) for mode in ("interp", "jit")}
print("Steady-state clock", options.clock, "(preparation and restart use wall time)")
print("Incremental ns per iteration", increment)
print("r", {mode: increment[mode] / increment["aot"] for mode in modes})
for mode in c:
    print(mode, "c (ns)", {row["entry"]: overhead(row, mode) for row in samples if row["entry"] in ("empty", "narrow", "wide")})
for row in rows:
    if "prepare" in row or "restart" in row:
        print({k: v for k, v in row.items() if k not in ("rejected", "reused", "version")})
        if "prepare" in row:
            print("Rejected", sorted({item[0] for item in row["rejected"]}), "Retained", row["reused"])
    if "plain" in row:
        print(row["entry"], "plain ns", time(row, "plain"), "unchanged ns", time(row, "unchanged"))
print("loop hot f_est to_vm to_native to_jit to_aot ops aot_us interp_us jit_us interp_residual_us jit_residual_us")
for row in samples:
    if "aot" not in row or row["entry"] == "kernel":
        continue
    native = time(row, "aot")
    interp = row["interp"]
    metrics = [round(time(row, mode) / 1000, 3) for mode in modes]
    hot = f = "-"
    if row["entry"] in ("inner", "outer"):
        hot = row["input"][1]
        assert row["input"][2] == iterations
        f = round(hot * increment["aot"] / native, 4)
        for mode in c:
            estimate = native + hot * (increment[mode] - increment["aot"]) + boundaries(row, mode) * c[mode]
            metrics.append(round((time(row, mode) - estimate) / 1000, 3))
    print(row["entry"], hot, f, interp["to_vm"], interp["to_native"], row["jit"]["to_jit"], row["jit"]["to_aot"], interp["ops"], *metrics)

# Fit each calling pattern independently. This describes the measurements,
# not the error in the separately calibrated f, r, N, c model above.
for loop in ("inner", "outer"):
    sweep = [row for row in samples if "aot" in row and row["entry"] == loop]
    x = [row["input"][1] for row in sweep]
    if sorted(x) != [0, iterations // 100, iterations // 10, iterations // 2, iterations]:
        raise ValueError(f"incomplete sweep for {loop}")
    for mode in c:
        y = [time(row, mode) - time(row, "aot") for row in sweep]
        mx, my = mean(x), mean(y)
        slope = sum((a - mx) * (b - my) for a, b in zip(x, y)) / sum((a - mx)**2 for a in x)
        offset = my - slope * mx
        residual = sum((slope * a + offset - b)**2 for a, b in zip(x, y))
        variance = sum((b - my)**2 for b in y)
        print(loop, mode, "ns/step", slope, "intercept ns", offset, "R^2", 1 - residual / variance if variance else None)
