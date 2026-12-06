"""成对交替计时：比较上界消融变体与原文的每帧时间。

用法（仓库根）：

    python3 native/region_probe/measure.py --artifacts <制品> --script <脚本> --modules <模块…> \
        --baseline <原文.c> --variant <变体.c> [--variant ...] [--rounds 5]

逐轮轮换变体顺序以抵消顺序效应，报每帧中位数、MAD 以及相对原文的比值。
计时只在 `bench-sealed` 的计时段内（预热帧不计）。
"""

import argparse
import json
import pathlib
import statistics
import sys
import tempfile

from check import base_environment, find_binary, run


def median_mad(values):
    center = statistics.median(values)
    return center, statistics.median(abs(value - center) for value in values)


def execute(options, out):
    work = pathlib.Path(options.worktree).resolve()
    env = base_environment()
    program = find_binary(work, "program")
    artifacts = str(pathlib.Path(options.artifacts).resolve())
    script_path = str(pathlib.Path(options.script).resolve())
    sides = [("baseline", pathlib.Path(options.baseline).resolve())] + [
        (pathlib.Path(variant).stem.rsplit("_", 1)[-1], pathlib.Path(variant).resolve())
        for variant in options.variant
    ]
    samples = {name: [] for name, _ in sides}
    timed_frames = None
    for round_index in range(options.rounds):
        order = sides[round_index % len(sides) :] + sides[: round_index % len(sides)]
        for name, source in order:
            tag = out / f"{name}_{round_index}"
            tag.mkdir(parents=True, exist_ok=True)
            run_env = {**env, "N6_REGION_C": str(source), "N6_WARMUP": str(options.warmup), "N6_REPEATS": "1"}
            code = run(
                [str(program), "bench-sealed", artifacts, script_path, str(tag), *options.modules],
                run_env,
                work,
                tag / "stdout.txt",
                tag / "stderr.txt",
            )
            if code != 0:
                print(f"{name} 第 {round_index} 轮失败，见 {tag / 'stderr.txt'}")
                return 1
            line = next(
                line
                for line in (tag / "stdout.txt").read_text(encoding="utf-8", errors="replace").splitlines()
                if line.startswith("{")
            )
            record = json.loads(line)
            timed_frames = record["timed"]
            per_frame = record["native_ns"][0] / record["timed"]
            samples[name].append(per_frame)
    center, _ = median_mad(samples["baseline"])
    print(f"{'变体':<16} {'每帧 ns':>12} {'MAD':>10} {'相对原文':>10}")
    for name, _ in sides:
        value, spread = median_mad(samples[name])
        ratio = value / center
        print(f"{name:<16} {value:12.1f} {spread:10.1f} {ratio:10.4f}")
    print(f"\n每轮计时帧数 {timed_frames}，轮数 {options.rounds}，原文中位数 {center:.1f} ns/帧")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worktree", default=".")
    parser.add_argument("--artifacts", required=True)
    parser.add_argument("--script", required=True)
    parser.add_argument("--modules", nargs="+", required=True)
    parser.add_argument("--baseline", required=True)
    parser.add_argument("--variant", action="append", default=[])
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--warmup", type=int, default=20)
    parser.add_argument("--work", default=None, help="临时工作目录；默认使用系统临时目录")
    options = parser.parse_args()

    if options.work is not None:
        out = pathlib.Path(options.work).resolve()
        out.mkdir(parents=True, exist_ok=True)
        return execute(options, out)
    with tempfile.TemporaryDirectory(prefix="faux-region-measure-") as tempdir:
        return execute(options, pathlib.Path(tempdir))


if __name__ == "__main__":
    sys.exit(main())
