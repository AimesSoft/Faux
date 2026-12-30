"""用完整构建工具制备变更，移到不带源码解析器的运行器检查和采用。"""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def check(full, pipeline, receiver, root):
    examples = Path(__file__).resolve().parents[1] / "examples" / "evolving"

    def run(exe, *args, commands=(), reject=False, deployed=False):
        result = subprocess.run(
            [exe, *args], cwd=root, text=True, capture_output=True,
            env={"PATH": "/absent"} if deployed else None,
            input="".join(json.dumps(command) + "\n" for command in commands),
        )
        assert (result.returncode == 0) != reject, (args, result.stdout, result.stderr)
        return result.stdout

    run(full, "--cache", "cache", "build", "base", examples / "quote.fox",
        "--mods", examples / "reprice.fox")
    run(full, "run", "base", commands=[{"op": "archive", "path": "base.json"}])
    edits = [
        {"revise": "quote::adjust", "body": "{ n+4*unit }"},
        {"add": "module tax : sim\nuse std.math.*\n"
                "fn ratio()->fix { unit(1.25) }\n"
                "patch raise on quote.adjust { map(x) { x + #fee 1 } }"},
    ]
    (root / "edits.json").write_text(json.dumps(edits))
    run(pipeline, "release", "change", "base.json", "delta", "edits.json")
    run(pipeline, "release", "derive", "base.json", "after.json", "delta")
    delta = json.loads((root / "delta").read_text())
    assert all("module" in edit or "block" in edit["body"] for edit in delta["edits"])
    assert any(edit.get("module", {}).get("module") == ["std", "math"] for edit in delta["edits"])

    def call(name, *args):
        return {"op": "call", "entry": name, "args": args}

    # 编制首个扩展后，只把定义图和结构化编辑交给没有文本前端的接收端。
    run(full, "--cache", "cache", "build", "notes", examples / "self_edit.fox")
    run(full, "run", "notes", commands=[{"op": "archive", "path": "notes.json"}])
    growth = [{"add": "module growth : sim\nfn scale(x:i32)->i32 { 2*x }\n"
                      "patch wrap on notebook.score { around(n) { scale(next(n)) } }"}]
    (root / "growth.json").write_text(json.dumps(growth))
    run(pipeline, "release", "change", "notes.json", "ready", "growth.json")
    prepared = json.loads((root / "ready").read_text())
    assert all("module" in edit for edit in prepared["edits"])
    tip = [{"add": "module tip : sim\npatch bump on notebook.score { around(n) { next(n) + 3 } }"}]
    (root / "tip.json").write_text(json.dumps(tip))
    run(pipeline, "release", "change", "notes.json", "also", "tip.json")
    wrap, bump = [(root / path).read_text() for path in ("ready", "also")]

    # 工具端核对两版完整工程。单独导出一份明确舍弃源码的同版本定义图。
    def project(op, *args):
        return json.loads(run(pipeline, "release", "project", op, "repository", *args))

    seed = root / "seed"
    seed.mkdir()
    for name in ("service.fox", "source_project.fox", "rule.fox", "correction.fox"):
        shutil.copyfile(examples / name, seed / name)
    project("build", seed, "service.fox", "source_project.fox", "--mods", "rule.fox", "correction.fox")
    initial = project("export", "original.json")
    project("checkout", "workspace")
    rule = root / "workspace" / "rule.fox"
    revised = rule.read_bytes().replace(b"value * 2", b"value * 4").replace(b"\n", b"\r\n")
    revised = "// 设备上收到的修订\r\n".encode() + revised
    rule.write_bytes(revised)
    project("publish", "workspace")
    next_pair = project("export", "revised.json")
    detached = project("export", "standalone.json", "--structured")
    assert initial["version"] != next_pair["version"]
    assert initial["projectRevision"] != next_pair["projectRevision"]
    assert detached == dict(next_pair, projectRevision=None)
    mismatched = json.loads((root / "revised.json").read_bytes())
    document = next(f for f in mismatched["project"]["files"] if f["path"] == "rule.fox")
    document["text"] += "// 归档外的修改\r\n"
    (root / "mismatched.json").write_text(json.dumps(mismatched))
    run(full, "--cache", "project-cache", "import", "original", "original.json")
    run(full, "--cache", "project-cache", "import", "standalone", "standalone.json")
    for directory in ("seed", "repository", "workspace", "project-cache"):
        shutil.rmtree(root / directory)
    for archive in ("original.json", "standalone.json"):
        (root / archive).unlink()

    def check_project(profile, live):
        published = "published-" + profile
        draft = "draft-" + profile
        receive = call("service::receive", "two")
        prepare = dict(initial, op="prepareArchive", generation=0, path="revised.json")
        stale = dict(prepare, projectRevision=next_pair["projectRevision"])
        bad = dict(prepare, path="mismatched.json")
        report, first, old, mixed, plan, adopted, second, exported = live("original", [
            {"op": "report"}, receive, stale, bad, prepare, {"op": "adopt"}, receive,
            {"op": "export", "dir": published},
        ], reject=True)
        assert not report["result"]["compiled"] and not report["result"]["bytecode"]
        assert "rule::weight" in report["result"]["aot"]
        assert first["result"] == 5 and old["status"] == "Stale"
        assert mixed["status"] == "Conflict" and "工程修订" in mixed["error"], mixed
        assert plan["status"] == "Prepared" and adopted["status"] == "Adopted"
        selected = plan["result"]["report"]
        assert "service::receive" in selected["aot"]
        if profile == "jit":
            assert "rule::weight" in selected["compiled"] and not selected["bytecode"]
        else:
            assert "rule::weight" in selected["bytecode"] and not selected["compiled"]
        assert second["result"] == 12 and exported["status"] == "Exported"
        for response in (report, first, old, mixed, plan):
            assert response["generation"] == 0
            assert all(response[k] == v for k, v in initial.items()), response
        for response in (adopted, second, exported):
            assert response["generation"] == 1
            assert all(response[k] == v for k, v in next_pair.items()), response

        # 接收端不解析源码，仍能重开、导出原文、检查和执行。不能静默丢弃工程。
        run(receiver, "project", published, draft, deployed=True)
        assert (root / draft / "rule.fox").read_bytes() == revised
        assert (root / draft / ".faux-base.json").read_bytes() == (root / "revised.json").read_bytes()
        patch = {"patch": "later::extra", "target": "rule::weight", "key": "$entry",
                 "op": "add", "value": 2}
        change = {"op": "prepare", "change": [patch]}
        self_edit = call("source_project::edit", "rule::weight", "6")
        refused, message, reopened = live(published, [change, self_edit, receive], reject=True)
        assert refused["status"] == "Conflict" and "文本前端" in refused["error"], refused
        assert "文本前端" in json.loads(message["result"])["error"], message
        assert reopened["result"] == 7 and reopened["generation"] == 0
        assert reopened["projectRevision"] == next_pair["projectRevision"]

        # 显式选择不带工程的发布物后，同一份结构化补丁可以直接在接收端采用。
        applied = live("standalone", [change, {"op": "adopt"}, receive])
        assert applied[0]["version"] == next_pair["version"]
        assert all(r.get("projectRevision") is None for r in applied)
        assert applied[2]["generation"] == 1 and applied[2]["result"] == 9, applied
        own = live("standalone", [self_edit, call("source_project::status"), receive])
        assert [r["result"] for r in own] == ["Pending", "Adopted", 9], own
        assert own[-1]["generation"] == 1 and own[-1].get("projectRevision") is None
        print(profile, "project 5 -> 12, reopened 7, detached 9")

    for profile in ["interpreter", "jit"]:
        def live(app, commands, reject=False):
            text = run(receiver, "--profile", profile, "run", app,
                       commands=commands, reject=reject, deployed=True)
            return [json.loads(line) for line in text.splitlines()]

        # 接收端不能重新解析源码。失败后初版仍可用。
        refused = live("base", [{"op": "prepare", "change": [e]} for e in edits]
                       + [call("quote::total", 1)], reject=True)
        for failure in refused[:2]:
            assert failure["status"] == "Conflict" and "文本前端" in failure["error"], failure
        assert refused[-1]["generation"] == 0 and refused[-1]["result"] == 2
        replies = live("base", [
            {"op": "report"}, {"op": "prepare", "change": delta}, {"op": "adopt"},
            {"op": "archive", "path": "observed.json"}, call("quote::total", 1),
            call("reprice::update"), call("reprice::status"), call("reprice::bonus"),
            call("reprice::status"), call("reprice::indirect", 1),
            {"op": "export", "dir": profile},
        ])
        first = replies[0]["result"]
        assert not first["compiled"] and not first["bytecode"]
        assert (root / "after.json").read_bytes() == (root / "observed.json").read_bytes()
        assert [v["result"] for v in replies[4:10]] == [6, 6, "Adopted", 4, "Adopted", 8]
        assert replies[-1]["generation"] == 3
        # 第三方在重启后修改后来引入的子句，通过标签选中它内部的加数。
        more = [{"patch": "again::raise", "target": "tax::raise", "key": "fee", "op": "add", "value": 5}]
        reopened = live(profile, [call("quote::total", 1),
                         {"op": "prepare", "change": more}, {"op": "adopt"},
                         call("reprice::indirect", 1)])
        assert reopened[0]["version"] == replies[-1]["version"]
        assert [reopened[0]["result"], reopened[-1]["result"]] == [8, 13]
        print(profile, "2 -> 6 -> 4 -> 8 -> 13")

        score = call("notebook::score", 1)
        for changes, expected in [([wrap, bump], 10), ([bump, wrap], 7)]:
            batch = call("notebook::apply_batch", changes)
            replies = live("notes", [
                call("notebook::apply_batch", [wrap, wrap]), call("notebook::report"),
                call("notebook::apply_batch", [wrap, json.dumps(delta)]), call("notebook::report"),
                batch, call("notebook::status"), score, batch, call("notebook::report"), score,
            ])
            for i in (1, 3, 8):
                assert json.loads(replies[i]["result"])["error"], replies[i]
            assert [r["generation"] for r in replies] == [0] * 4 + [1] * 6
            assert [r["result"] for r in replies[4:8]] == [2, "Adopted", expected, expected]
            assert replies[-1]["result"] == expected
        print(profile, "batch 10, reversed 7")
        adjust = call("notebook::adjust_use", "bonus::tip", "growth::scale", "/uses/0", 3)
        publish = "notes-" + profile
        chain = live("notes", [
            call("notebook::compose", json.dumps(prepared["edits"])),
            adjust, dict(score, sample=True), call("growth::scale", 2),
            call("notebook::compose", '[{"remove":"growth"}]'), call("notebook::status"),
            {"op": "export", "dir": publish},
        ])
        assert [r["result"] for r in chain[:6]] == [2, 4, 7, 4, 7, "Conflict"], chain
        assert chain[2]["sample"]["version"] == chain[5]["version"]

        # 从发布目录只移交定义，不带原平台的库。接收端没有源码前端和外部工具。
        definitions = root / ("definitions-" + profile)
        definitions.mkdir()
        (definitions / "release.json").write_bytes((root / publish / "release.json").read_bytes())
        run(receiver, "report", definitions, deployed=True, reject=True)
        tip = json.loads(run(receiver, "inspect", definitions, "bonus::tip", deployed=True))
        assert tip["origin"]["module"] == "bonus"
        archive = "archive-" + profile + ".json"
        receipt = json.loads(run(receiver, "archive", definitions, archive, deployed=True))
        assert receipt["version"] == chain[-1]["version"]
        rebuilt = "rebuilt-" + profile
        run(full, "--cache", "cache", "import", rebuilt, archive)
        check = live(rebuilt, [{"op": "report"}, score])
        assert check[1]["version"] == receipt["version"] and check[1]["result"] == 7
        assert not check[0]["result"]["compiled"] and not check[0]["result"]["bytecode"]
        # 第三位作者重开，按已引入的子句身份打补丁，再同时撤回相互依赖的扩展。
        revise = [{"patch": "third::more", "target": "bonus::tip",
                   "key": "$entry", "op": "add", "value": 5}]
        erase = [{"remove": name} for name in ["growth", "bonus", "third"]]
        after = live(publish, [score, {"op": "inspect", "id": "bonus::tip"},
                     {"op": "prepare", "change": revise}, {"op": "adopt"}, score,
                     call("growth::scale", 2), call("notebook::compose", json.dumps(erase)), score])
        assert after[1]["result"]["origin"]["module"] == "bonus"
        assert [after[i]["result"] for i in [0, 4, 5, 6, 7]] == [7, 12, 4, 12, 2], after
        assert after[7]["version"] == prepared["base"]
        rebuilt_results = live(rebuilt, [{"op": "prepare", "change": revise}, {"op": "adopt"}, score])
        assert rebuilt_results[-1]["result"] == 12
        assert rebuilt_results[-1]["version"] == after[4]["version"]
        print(profile, "2 -> 4 -> 7 -> 12 -> 2")
        check_project(profile, live)


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit("test_structured.py faux-live faux-pipeline structured-faux-live")
    with tempfile.TemporaryDirectory() as tmp:
        check(*(Path(arg).resolve() for arg in sys.argv[1:]), Path(tmp))
