"""生成区域量具验收用的确定性输入脚本（仅覆盖仓库内公开样例）。

用法：
    python3 native/region_probe/script.py <fields|array|query> <帧数> <输出.json>

所有脚本都发出确定性的固定输入序列，同一份制品与同一份脚本每次跑出的计数逐项相同；
`check.py` 将实测计数与仓库内提交的期望文件精确比较。
"""

import json
import pathlib
import sys

SAMPLES = {
    # `bench/faux/fields.fox`：纯局部记录计算循环 + 资源读写。
    "fields": {"call": None, "event": None},
    # `bench/faux/array.fox`：帧内定长数组读写与越界检查循环。
    "array": {"call": None, "event": None},
    # `bench/faux/query.fox`：实体生成、组件安装、查询遍历与销毁（覆盖宿主回调与位置有效性检查）。
    "query": {"call": None, "event": None},
}


def build(name, frames):
    sample = SAMPLES[name]
    if sample["event"] is None:
        inputs = [[] for _ in range(frames)]
    else:
        inputs = [[{"type": "InputEvent", "data": sample["event"]}] for _ in range(frames)]
    script = {"frames": frames, "inputs": inputs}
    if sample["call"]:
        script["call"] = sample["call"]
    return script


def main():
    if len(sys.argv) != 4:
        raise SystemExit(
            f"用法：python3 native/region_probe/script.py <{'|'.join(SAMPLES)}> <帧数> <输出.json>"
        )
    name, frames, out = sys.argv[1], int(sys.argv[2]), pathlib.Path(sys.argv[3])
    if name not in SAMPLES:
        raise SystemExit(f"未知样例 {name}，可用：{', '.join(SAMPLES)}")
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(build(name, frames), separators=(",", ":")), encoding="utf-8")
    print(out)


if __name__ == "__main__":
    main()
