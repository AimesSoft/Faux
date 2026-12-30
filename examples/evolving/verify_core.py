"""在不含标准调度库、展示库和图形外壳的临时源码树中运行框架独立性检查。"""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]


OPTIONAL = {f"{name}.fox" for name in (
    "game", "shell", "assets", "channel", "tide", "voxel", "worldgen",
    "motion", "canvas", "rig", "cloth", "toys",
)}


def verify(work):
    for folder in ("compiler", "exec", "mid", "vm", "runtime", "native", "pipeline", "tools/fauxdoc",
                   "examples/evolving", "bench/stream", "asmlab/portable", "std"):
        skip = ["target", "__pycache__"]
        if folder == "std":
            skip.extend(OPTIONAL)
        shutil.copytree(ROOT / folder, work / folder, ignore=shutil.ignore_patterns(*skip))
    shutil.copyfile(ROOT / "bench/results.json", work / "bench/results.json")
    remaining = OPTIONAL.intersection(os.listdir(work / "std"))
    if remaining:
        raise RuntimeError(f"测试副本中仍有可选库 {sorted(remaining)}")

    target = Path(os.environ.get("CARGO_TARGET_DIR", work / "target")).resolve()
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))

    def test(package, *args):
        subprocess.run(["cargo", "test", "--locked", "--offline", "--no-default-features",
                        "--manifest-path", package + "/Cargo.toml", *args],
                       cwd=work, env=env, check=True)

    test("compiler", "--test", "library", "--test", "host_calls")
    # 与兼容测试共用一个测试目标时，编译整个目标，只执行无适配器的用例。
    test("compiler", "--test", "round5", "--", "--skip", "adapter::")
    test("compiler", "-p", "faux-web")
    test("tools/fauxdoc", "--", "component_role", "replacing_the_protocol", "links_and_column_labels")
    test("mid", "--test", "build", "--test", "checks", "--test", "eval")
    test("vm", "--lib", "--test", "differential")
    test("pipeline", "--test", "frameworks", "--test", "release_dependencies")
    test("pipeline", "--test", "extern_host", "--test", "runner", "--test", "release_generics",
         "--", "ordinary_", "empty_records_with_shell_names", "methods_only_share")
    test("native", "--features", "faux-vm/count", "--test", "frameworks", "--test", "live_cli")
    test("native", "--features", "faux-vm/count", "--test", "bundle_and_save", "--test", "extern_aot",
         "--", "ordinary_", "concurrent_builders", "source_and_aot_exchange")
    test("runtime/host")
    for command in (["test-c.sh"], ["test-native.sh"], ["test-native.sh", "static"]):
        subprocess.run(["sh", *command], cwd=work / "runtime/host", env=env, check=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="faux-core-") as directory:
        verify(Path(directory))
