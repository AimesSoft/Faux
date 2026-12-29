"""Read one complete evolution_cost JSONL stream, keeping the model separate from timing."""
import json
import sys

rows = list(map(json.loads, sys.stdin))
samples = [row for row in rows if "entry" in row]


def time(row, mode):
    return row[mode]["ns"]


def boundaries(row):
    return row["interp"]["to_vm"] + row["interp"]["to_native"]


def overhead(row):
    return (time(row, "interp") - time(row, "aot")) / boundaries(row)


zero, full = [row for row in samples if row["entry"] == "kernel"]
empty, = [row for row in samples if row["entry"] == "empty"]
iterations = full["input"][1]
modes = ("aot", "interp", "jit")
increment = {mode: (time(full, mode) - time(zero, mode)) / iterations for mode in modes}
c = overhead(empty)
print("Incremental ns per iteration", increment)
print("r", {mode: increment[mode] / increment["aot"] for mode in modes})
print("c (ns)", {row["entry"]: overhead(row) for row in samples if row["entry"] in ("empty", "narrow", "wide")})
for row in rows:
    if "prepare" in row or "restart" in row:
        print({k: v for k, v in row.items() if k not in ("rejected", "reused", "version")})
        if "prepare" in row:
            print("Rejected", sorted({item[0] for item in row["rejected"]}), "Retained", row["reused"])
    if "plain" in row:
        print(row["entry"], "plain ns", time(row, "plain"), "unchanged ns", time(row, "unchanged"))
print("loop hot f_est to_vm to_native ops aot_us interp_us jit_us interp_residual_us jit_residual_us")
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
        for mode, crossings in (("interp", boundaries(row)), ("jit", 0)):
            estimate = native + hot * (increment[mode] - increment["aot"]) + crossings * c
            metrics.append(round((time(row, mode) - estimate) / 1000, 3))
    print(row["entry"], hot, f, interp["to_vm"], interp["to_native"], interp["ops"], *metrics)
