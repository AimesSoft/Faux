"""区域 C 替换钩子与量具变体的端到端验收：派生变体 → 逐个 clang 编译 → 计数输出与期望文件逐项相等。

用法（仓库根，需先有 release 构建的 `program`；如传 `--sources` 另需 `fauxc`）：

    python3 native/region_probe/check.py \
        --sources bench/faux/common.fox bench/faux/fields.fox \
        --script <脚本.json> --modules bench kernel \
        --expected native/region_probe/expected/bench_fields_300.json

也可以传入已由 `fauxc emit` 生成的 `--artifacts <制品目录>`。

流程：
1. 用未打钩子的镜像跑一次 `bench-sealed`，拿生成的 `hosted.c`；
2. `variants.py` 从它派生计数版与上界消融版；
3. 每个变体各单独过一遍 `clang -std=c11 -O2 -c`；
4. 计数版整条链路跑一次 `bench-sealed` 出计数，再跑一次 `compare-sealed` 与参考驱动逐帧对照；
5. 把计数版打印的 `PROBE_COUNT` 组成有序字典，与期望文件逐项精确比较。

上界消融版是故意不合法的探针，只要求编译通过，不跑语义对照。
"""

import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile


def find_binary(work, name):
    """按 `CARGO_TARGET_DIR` 或 `<work>/target` 查找 release 二进制。"""
    target_dir = pathlib.Path(os.environ["CARGO_TARGET_DIR"]) if "CARGO_TARGET_DIR" in os.environ else work / "target"
    release = target_dir / "release"
    candidates = [release / f"{name}.exe", release / name] if sys.platform == "win32" else [release / name]
    for candidate in candidates:
        if candidate.exists():
            return candidate
    raise FileNotFoundError(f"找不到 release 可执行文件 {name}（已查找：{', '.join(str(p) for p in candidates)}）")


def base_environment():
    env = dict(os.environ)
    env["PYTHONUTF8"] = "1"
    return env


def run(arguments, env, cwd, stdout, stderr):
    with open(stdout, "w", encoding="utf-8") as out, open(stderr, "w", encoding="utf-8") as err:
        return subprocess.run(arguments, env=env, cwd=cwd, stdout=out, stderr=err).returncode


def execute(options, out):
    work = pathlib.Path(options.worktree).resolve()
    env = base_environment()
    program = find_binary(work, "program")
    count_env = {**env, "N6_WARMUP": "0", "N6_REPEATS": "1"}

    if options.artifacts:
        artifacts = pathlib.Path(options.artifacts).resolve()
    else:
        fauxc = find_binary(work, "fauxc")
        artifacts = out / "artifacts"
        artifacts.mkdir(parents=True, exist_ok=True)
        sources = [str(pathlib.Path(src).resolve()) for src in options.sources]
        code = run([str(fauxc), "emit", *sources, "-o", str(artifacts)], env, work, out / "emit.stdout", out / "emit.stderr")
        if code != 0:
            print((out / "emit.stderr").read_text(encoding="utf-8", errors="replace"))
            raise RuntimeError(f"fauxc emit 失败（退出码 {code}）")

    script_path = str(pathlib.Path(options.script).resolve())

    def bench(tag, region_c=None):
        tagdir = out / tag
        tagdir.mkdir(parents=True, exist_ok=True)
        run_env = dict(count_env)
        if region_c is not None:
            run_env["N6_REGION_C"] = str(region_c)
        code = run(
            [str(program), "bench-sealed", str(artifacts), script_path, str(tagdir), *options.modules],
            run_env,
            work,
            tagdir / "stdout.txt",
            tagdir / "stderr.txt",
        )
        return code, tagdir

    # 1. 生成原文
    code, base = bench("gen")
    if code != 0:
        print((base / "stderr.txt").read_text(encoding="utf-8", errors="replace"))
        raise RuntimeError(f"生成托管区域 C 失败（退出码 {code}）")
    generated = base / "hosted.c"
    if not generated.exists():
        raise RuntimeError("镜像没有托管区域入口")
    print(f"生成 {generated}（{generated.stat().st_size} 字节）")

    # 2. 派生变体。`n3.h` 是同一会话表头，拷到变体目录供单独 clang 编译。
    variants = out / "variants"
    script_dir = pathlib.Path(__file__).resolve().parent
    subprocess.run([sys.executable, str(script_dir / "variants.py"), str(generated), str(variants)], check=True, env=env)
    shutil.copy2(base / "n3.h", variants / "n3.h")

    # 3. 每个变体都过 clang；计数版另跑整条链路并产出计数。
    failures = []
    clang = shutil.which("clang", path=env.get("PATH", "")) or "clang"
    for variant in sorted(variants.glob("*.c")):
        tagdir = out / f"run_{variant.stem}"
        tagdir.mkdir(parents=True, exist_ok=True)
        object_file = tagdir / f"{variant.stem}.o"
        compile_result = subprocess.run(
            [clang, "-std=c11", "-O2", "-I", str(variants), "-c", str(variant), "-o", str(object_file)],
            env=env,
            cwd=work,
            capture_output=True,
            text=True,
        )
        if compile_result.returncode != 0:
            failures.append(variant.name)
            print(f"FAIL {variant.name}: clang={compile_result.returncode}")
            print(compile_result.stderr[-1500:])
            continue
        if variant.stem != "count":
            print(f"ok   {variant.name}: clang=0（上界探针只要求编译通过）")
            continue
        code, tagdir = bench(f"run_{variant.stem}", variant)
        compiled = any((tagdir / name).exists() for name in ("program.dll", "program.so", "program.dylib"))
        if code != 0 or not compiled:
            failures.append(variant.name)
            print(f"FAIL {variant.name}: bench={code} compiled={compiled}")
            stderr_path = tagdir / "stderr.txt"
            if stderr_path.exists():
                print(stderr_path.read_text(encoding="utf-8", errors="replace")[-1500:])
        else:
            print(f"ok   {variant.name}: clang=0 bench=0 计数已产出")

    # 4. 计数版必须与参考驱动逐帧一致：插桩只加自增，不该改行为。
    sealed = out / "count_compare"
    sealed.mkdir(parents=True, exist_ok=True)
    compare_env = dict(env)
    compare_env["N6_REGION_C"] = str(variants / "count.c")
    code = run(
        [str(program), "compare-sealed", str(artifacts), script_path, str(sealed), *options.modules],
        compare_env,
        work,
        sealed / "stdout.txt",
        sealed / "stderr.txt",
    )
    summary = ""
    for line in (sealed / "stdout.txt").read_text(encoding="utf-8", errors="replace").splitlines():
        if line.startswith("{"):
            summary = line
    print(f"\n计数版对参考驱动：exit={code} {summary}")
    if code != 0:
        failures.append("count 与参考驱动不一致")
        print((sealed / "stderr.txt").read_text(encoding="utf-8", errors="replace")[-1500:])

    # 5. 计数逐项相等
    produced = {}
    for line in (out / "run_count" / "stdout.txt").read_text(encoding="utf-8", errors="replace").splitlines():
        if line.startswith("PROBE_COUNT "):
            _, name, value = line.split()
            produced[name] = int(value)
    if not produced:
        failures.append("count 未输出 PROBE_COUNT")
    expected_path = pathlib.Path(options.expected)
    if expected_path.exists():
        expected = json.loads(expected_path.read_text(encoding="utf-8"))
    else:
        expected = {}
        print(f"\n注意：期望文件 {expected_path} 不存在，只打印实测计数（用 --write-expected 落盘）")
    if options.write_expected:
        expected_path.parent.mkdir(parents=True, exist_ok=True)
        expected_path.write_text(json.dumps(dict(sorted(produced.items())), indent=2) + "\n", encoding="utf-8")
        print(f"已写期望文件 {expected_path}")
        expected = produced
    print(f"\n计数（{len(produced)} 项）对期望 {options.expected}：")
    mismatched = []
    for name in sorted(set(produced) | set(expected)):
        want, got = expected.get(name), produced.get(name)
        mark = "ok " if want == got else "DIFF"
        if want != got:
            mismatched.append(name)
        print(f"  {mark} {name:18s} 期望={want} 实测={got}")
    if failures or mismatched:
        print(f"\n失败：编译={failures} 计数={mismatched}")
        return 1
    print("\n全部变体编译通过，计数逐项相等")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worktree", default=".")
    source_group = parser.add_mutually_exclusive_group(required=True)
    source_group.add_argument("--artifacts", help="已有制品目录")
    source_group.add_argument("--sources", nargs="+", help="源码 .fox 列表（现场用 fauxc emit 编译）")
    parser.add_argument("--script", required=True)
    parser.add_argument("--modules", nargs="+", required=True)
    parser.add_argument("--expected", required=True)
    parser.add_argument("--write-expected", action="store_true", help="把本次实测计数写成期望文件")
    parser.add_argument("--work", default=None, help="临时工作目录；默认使用系统临时目录")
    options = parser.parse_args()

    if options.work is not None:
        out = pathlib.Path(options.work).resolve()
        out.mkdir(parents=True, exist_ok=True)
        return execute(options, out)
    with tempfile.TemporaryDirectory(prefix="faux-region-probe-") as tempdir:
        return execute(options, pathlib.Path(tempdir))


if __name__ == "__main__":
    sys.exit(main())
