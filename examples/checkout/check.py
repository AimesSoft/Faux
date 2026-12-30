"""Exercise the checkout example and its extension across two independent edits."""
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "compiler/target")).resolve()
FAUXC = TARGET / "release" / ("fauxc.exe" if os.name == "nt" else "fauxc")
HOST = HERE / "checkout.fox"
PATCH = HERE / "free_shipping.fox"


def fauxc(*args):
    return subprocess.run(
        [FAUXC, *args], cwd=ROOT, check=True, stdout=subprocess.PIPE,
        encoding="utf-8",
    ).stdout


def check_result(host, expected, patched=False):
    mods = ["--mod", PATCH] if patched else []
    output = fauxc("run", host, *mods, "--call", "checkout.main", "--frames", "0")
    # The CLI also prints compilation statistics and the frame count.
    values = [line for line in output.splitlines() if line.isdecimal()]
    if values != [str(expected)]:
        raise AssertionError(f"Expected {expected} from {host} (patch={patched})\n{output}")


def check_revision(original, edited, directory):
    fauxc("emit", edited, "--base", "2", "--prior", original, "-o", directory)
    reports = json.loads(fauxc(
        "compat", original / "checkout.json", directory / "checkout.json",
        original / "free_shipping.json",
    ))
    return next(report for report in reports if report["module"] == "free_shipping")


def main():
    source = HOST.read_text(encoding="utf-8")
    with TemporaryDirectory() as tmp:
        edited = Path(tmp) / "checkout.fox"
        for expression, before, after in [
            ("total(99, 2)", 105, 105),
            ("total(100, 2)", 106, 100),
            ("total(101, 2)", 107, 101),
            ("shipping(2)", 6, 6),
        ]:
            edited.write_text(source.replace("total(100, 2)", expression), encoding="utf-8")
            check_result(edited, before)
            check_result(edited, after, patched=True)
            print(f"{expression}  {before} -> {after}")

        original = Path(tmp) / "v1"
        fauxc("emit", HOST, "--mod", PATCH, "--base", "1", "-o", original)
        if {p.stem for p in original.glob("*.json")} != {"checkout", "free_shipping", "std.core"}:
            raise AssertionError("Unexpected modules in the checkout example")

        rate = source.replace("4 + items", "5 + items")
        edited.write_text(rate, encoding="utf-8")
        report = check_revision(original, edited, Path(tmp) / "rate")
        if report["shape"] or "Ok" not in (report["composition"] or {}):
            raise AssertionError(report)
        edited.write_text(rate.replace("total(100, 2)", "total(99, 2)"), encoding="utf-8")
        check_result(edited, 106, patched=True)
        print("Rate change        call preserved, extension composes")

        inline = source.replace("subtotal + shipping(items)", "subtotal + 4 + items")
        edited.write_text(inline, encoding="utf-8")
        check_result(edited, 106)
        report = check_revision(original, edited, Path(tmp) / "inline")
        if not any(item["target"].startswith("checkout::total ") for item in report["shape"]):
            raise AssertionError(report)
        print("Call inlined       extension target lost in checkout::total")


if __name__ == "__main__":
    main()
