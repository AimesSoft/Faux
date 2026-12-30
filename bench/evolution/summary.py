"""Read one complete evolution_cost JSONL stream, keeping the model separate from timing."""
import argparse
import json
import sys
from collections import Counter
from statistics import mean, median

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--counts", type=argparse.FileType("r"),
                    help="read actual operation and boundary counts from a matching instrumented run")
parser.add_argument("--sites", type=argparse.FileType("r"),
                    help="check the per-site allocation replay for the same program, input and sites")
parser.add_argument("--require-fixed", action="store_true",
                    help="require the fixed and editable build catalogs absent in earlier measurements")
parser.add_argument("--clock", choices=("wall", "thread"), default="wall",
                    help="use wall time or the execution thread's CPU time for steady-state samples")
options = parser.parse_args()
rows = list(map(json.loads, sys.stdin))
samples = [row for row in rows if "entry" in row]


def check_controls(rows):
    if not options.require_fixed and not any("controls" in row for row in rows):
        return
    controls = [row for row in rows if "plain" in row]
    if (sorted(row["entry"] for row in controls) != ["inner", "outer"]
            or any(("controls" in row) != ("plain" in row) for row in rows)
            or any(controls[0][k] != controls[1][k] for k in ("controls", "version", "input", "result"))):
        raise ValueError("inconsistent fixed and editable samples")
    pair = controls[0]["controls"]
    if set(pair) != {"plain", "unchanged"}:
        raise ValueError("expected a fixed and an editable image")
    fixed, editable = pair["plain"], pair["unchanged"]
    for image in pair.values():
        if (any(type(image[k]) is not int or image[k] <= 0 for k in ("image_bytes", "bridges", "closed"))
                or any(type(image[k]) is not int or image[k] < 0 for k in ("guarded", "tabled", "table_bridges"))
                or image["guarded"] > image["tabled"]):
            raise ValueError("invalid native image measurements")
    if (any(fixed[field] != editable[field] for field in ("closed", "bridges"))
            or any(fixed[field] != 0 for field in ("table_bridges", "tabled", "guarded"))
            or editable["table_bridges"] == 0 or editable["tabled"] == 0):
        raise ValueError("invalid fixed or editable candidate set")


def check_samples(rows):
    """Reject mixed versions, incomplete intervals or inconsistent summaries."""
    version = rows[0]["version"]
    reopenings = {}
    check_controls(rows)
    with_workers = any("reload" in row for row in rows)
    for row in rows:
        if "edit" in row:
            version = row["version"]
        if row["version"] != version:
            raise ValueError(f"unexpected version for {row.get('entry', 'publication')}")
        if "restart" in row and (with_workers or "same_thread" in row):
            if with_workers:
                origin = row["reload"]
                if "same_thread" in row:
                    raise ValueError("mixed reload formats")
            else:
                # The earlier benchmark ran only a cold process and a live local reload.
                if not isinstance(row["same_thread"], bool):
                    raise ValueError("invalid same_thread flag")
                origin = "same_thread" if row["same_thread"] else "new_process"
            key = row["restart"], origin
            if key in reopenings:
                raise ValueError(f"duplicate reopen sample {key}")
            reopenings[key] = row
        if "entry" not in row:
            continue
        series = ("plain", "unchanged") if "plain" in row else ("aot", "interp", "jit")
        intervals = []
        cpu = []
        calls = {}
        for mode in series:
            data = row[mode]
            if mode in ("plain", "unchanged") and any(data.get(k, 0) != 0 for k in
                    ("ops", "to_vm", "to_native", "to_jit", "to_aot")):
                raise ValueError("the unchanged program entered another backend")
            if "bridges" in data:
                directions = {"interp": ("native_to_vm", "vm_to_native"),
                              "jit": ("aot_to_jit", "jit_to_aot")}.get(mode, ())
                calls[mode] = Counter()
                actual = Counter()
                for site in data["bridges"]:
                    key = site["key"]
                    location = key.get("site") or {}
                    if (key["direction"] not in directions or not location.get("node")
                            or not isinstance(location.get("ordinal"), int) or location["ordinal"] < 0
                            or not key.get("target") or site["calls"] <= 0):
                        raise ValueError(f"invalid call site in {row['entry']} {mode}")
                    actual[key["direction"]] += site["calls"]
                    # Inlining and calling conventions may change the physical caller and widths.
                    edge = directions.index(key["direction"]), location["node"], location["ordinal"], key["target"]
                    calls[mode][edge] += site["calls"]
                expected = Counter(native_to_vm=data["to_vm"], vm_to_native=data["to_native"],
                                   aot_to_jit=data["to_jit"], jit_to_aot=data["to_aot"])
                if actual != expected:
                    raise ValueError(f"inconsistent bridge counts in {row['entry']} {mode}")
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
        if calls.get("interp") != calls.get("jit"):
            raise ValueError(f"interpreter and JIT call sites disagree in {row['entry']}")
        if (cpu or options.clock == "thread") and len(cpu) != len(intervals):
            raise ValueError(f"incomplete thread timing for {row['entry']}")
        for group in (intervals, cpu):
            end = 0
            for start, duration in sorted(group):
                if start < end:
                    raise ValueError(f"overlap in {row['entry']}")
                end = start + duration

    if reopenings:
        origins = ["new_process", "same_thread"]
        if with_workers:
            origins.append("worker")
        keys = {(p, origin) for p in ("Interpreter", "Jit") for origin in origins}
        if set(reopenings) != keys:
            raise ValueError(f"need {origins} reloads in both profiles")
        cold = reopenings["Jit", "new_process"]
        if not cold["compiled"]:
            raise ValueError("the fresh process did not compile the edited entries")
        for (profile, origin), row in reopenings.items():
            live = origin != "new_process"
            if any(row[k] != cold[k] for k in ("version", "result", "input")):
                raise ValueError("reloaded programs, inputs or results differ")
            jit = profile == "Jit"
            if (set(row["bytecode"]) != (set() if jit else set(cold["compiled"]))
                    or row["compiled"] != (cold["compiled"] if jit and not live else [])
                    or row["reused_jit"] != (cold["compiled"] if jit and live else [])
                    or bool(row["compile_ns"]) != (jit and not live)):
                raise ValueError("inconsistent native reuse or interpretation on reload")


def candidates(row, mode):
    # Instrumentation can change the library size without changing the set of implementations.
    return {k: v for k, v in row.get("controls", {}).get(mode, {}).items() if k != "image_bytes"}


def attach_counts(timed, measured):
    """Attach counters only when both builds selected the same program and implementations."""
    fields = ("version", "edit", "prepare", "restart", "reload", "same_thread", "reused_jit", "reused", "inlined", "compiled", "bytecode",
              "rejected", "entry", "input", "result", "rounds", "repeat", "warmup")
    for a, b in zip(timed, measured, strict=True):
        for key in fields:
            if a.get(key) != b.get(key):
                raise ValueError(f"timings and counts disagree on {key} for {a.get('entry', 'publication')}")
        if "entry" not in a:
            continue
        for mode in ("plain", "unchanged"):
            if candidates(a, mode) != candidates(b, mode):
                raise ValueError(f"timings and counts disagree on {mode} candidates")
        if a["instrumented"] or not b["instrumented"]:
            raise ValueError("expected uninstrumented timings on stdin and instrumented data in --counts")
        modes = ("plain", "unchanged") if "plain" in a else ("aot", "interp", "jit")
        for mode in modes:
            for key in ("ops", "to_vm", "to_native", "to_jit", "to_aot"):
                a[mode][key] = b[mode][key]
            if "bridges" in b[mode]:
                a[mode]["bridges"] = b[mode]["bridges"]
            if mode != "interp" and a[mode]["ops"]:
                raise ValueError(f"unexpected VM operations for {mode}")


check_samples(rows)
if options.counts:
    counted = list(map(json.loads, options.counts))
    check_samples(counted)
    attach_counts(rows, counted)
elif any(not row.get("instrumented", True) for row in samples):
    parser.error("timings without instrumentation require --counts")


def check_sites(samples, allocations):
    def identity(record):
        return record["version"], record["entry"].removeprefix("load::"), tuple(record["input"])

    measured = {identity(row): row for row in samples if "aot" in row}
    seen = set()
    for record in allocations:
        key = identity(record)
        mode = {"interpreter": "interp", "jit": "jit"}[record["profile"]]
        if (key, mode) in seen:
            raise ValueError(f"duplicate allocation sample for {key} {mode}")
        seen.add((key, mode))
        if key not in measured:
            raise ValueError(f"unknown version or input in allocation replay for {key}")
        row = measured[key]
        sites = record["sites"]
        if row["result"] != record["result"] or row[mode]["bridges"] != [
                dict(site, requests=None) for site in sites]:
            raise ValueError(f"allocation replay disagrees on result or call sites for {key} {mode}")
        if (any(site["requests"] < 0 for site in sites)
                or sum(site["requests"] for site in sites) != record["inside"]):
            raise ValueError(f"inconsistent allocation counts for {key} {mode}")
        print("Allocation replay", key[1:], mode, "requests", record["requests"],
              "inside", record["inside"])
        for site in sites:
            data = site["key"]
            width = data["words"]
            words = [w * site["calls"] for w in width] if width is not None else None
            print(data["direction"], data["caller"], data["target"], data["site"],
                  "calls", site["calls"], "input/result words", words, "requests", site["requests"])
    if not seen or any((key, mode) not in seen for key, _ in seen for mode in ("jit", "interp")):
        raise ValueError("allocation replays need both profiles for every input")


if options.sites:
    check_sites(samples, map(json.loads, options.sites))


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
        if "controls" in row:
            print(row["entry"], "unchanged images", row["controls"])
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
