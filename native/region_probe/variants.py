"""从 `program` 生成的托管区域 C 派生量具变体：计数版与上界消融版。

用法（在仓库根运行）：

    python3 native/region_probe/variants.py <生成的 hosted.c> <输出目录>

产物：

- `count.c`：在每个检查点与宏入口处插入计数自增，动态库卸载或进程退出时打印
  `PROBE_COUNT <分项> <次数>`。
- `upper_<类别>.c`：把一整类检查换成「求值但不返回」（不合法，只作上界探针），
  其余一字不动；`upper_all.c` 把所列各类一起关掉。

变体只用于量具，不参与交付。`program` 的 `N6_REGION_C` 钩子把变体塞回链接，
所以变体必须能从同一份 `n3.h` 与同一 ABI 编过。

识别规则只依赖生成器的输出形态（宏名、`N6_*` 故障码、`n3_region_v2_*` 入口名），
不依赖任何样例程序的函数名或路径，换负载也能用。

计数口径是「这条检查或调用被实际执行了几次」，不是「失败了几次」。
"""

import pathlib
import re
import sys

# 计数分项顺序即计数槽号顺序。
# `charge`、`invalid_check`、`host_call` 在宏定义体里插桩，避免条件分支内的调用
# （例如 `if (active != index) { N6_HOST(2, ...); }` 或 `N6_RESERVE` 扩容）被误计或漏计。
SLOTS = [
    "charge",
    "overflow",
    "divide_zero",
    "out_of_bounds",
    "invalid_location",
    "invalid_check",
    "overlapping",
    "world_read",
    "world_write",
    "host_call",
]

SLOT_INDEX = {name: index for index, name in enumerate(SLOTS)}

# 函数体内的行级检查规则（宏定义行由 `macro_lines` 跳过）。
LINE_CHECKS = [
    ("overflow", re.compile(r"return n3_region_v2_fault\(ctx, N6_OVERFLOW,")),
    ("divide_zero", re.compile(r"return n3_region_v2_fault\(ctx, N6_DIVIDE_ZERO,")),
    ("out_of_bounds", re.compile(r"return n3_region_v2_fault\(ctx, N6_OUT_OF_BOUNDS,")),
    ("invalid_location", re.compile(r"return n3_region_v2_fault\(ctx, N3_INVALID_LOCATION,")),
    ("overlapping", re.compile(r"return n3_region_v2_fault\(ctx, N6_OVERLAPPING,")),
    ("world_read", re.compile(r"\bn3_region_v2_(?:read|read_sum)\(")),
    ("world_write", re.compile(r"\bn3_region_v2_write\(")),
]

# 宏内插桩规则：匹配宏定义体内的锚点行，在该行前插入计数自增（带续行反斜杠）。
MACRO_CHECKS = [
    ("charge", re.compile(r"^\s*#define\s+N6_CHARGE\([^)]*\)\s+do\s*\{\s*\\$"), 1),
    ("invalid_check", re.compile(r"^\s*#define\s+N6_CHECK\([^)]*\)\s+do\s*\{\s*\\$"), 1),
    ("host_call", re.compile(r"^\s*N6_STATUS\(n3_region_v2_host\("), 2),
]

PROLOGUE = """/* ==== 量具：静态计数表与退出汇报（native/region_probe/variants.py 生成） ==== */
#include <stdio.h>
#include <stdlib.h>

enum { PROBE_SLOTS = %(slots)d };
static unsigned long long probe_counts[PROBE_SLOTS];
static const char *const probe_names[PROBE_SLOTS] = {
%(names)s};

static void probe_report(void) {
    int index;
    for (index = 0; index < PROBE_SLOTS; ++index)
        if (probe_names[index]) fprintf(stdout, "PROBE_COUNT %%s %%llu\\n", probe_names[index], probe_counts[index]);
    fflush(stdout);
}

#if defined(_WIN32)
__attribute__((constructor)) static void probe_init(void) { atexit(probe_report); }
#else
__attribute__((destructor)) static void probe_fini(void) { probe_report(); }
#endif
"""

# 上界消融：名字 -> 说明。实际变换见下面的 `ablation`。
UPPER = [
    ("charge", "关掉全部计费"),
    ("overflow", "关掉全部溢出检测（保留 __builtin_*_overflow 的求值，只去掉失败返回）"),
    ("bounds", "关掉全部越界检查"),
    ("world_check", "关掉世界读写的见证与安装号校验，以及位置有效性检查"),
    ("divide_zero", "关掉全部除零检查"),
]


def macro_lines(lines):
    """标出 `#define` 及其续行（反斜杠结尾）。"""
    inside = False
    for line in lines:
        skipping = inside or line.lstrip().startswith("#define")
        yield line, skipping
        inside = line.rstrip("\r\n").endswith("\\") if skipping else False


def instrument(text):
    """插桩：返回（新文本，各分项静态插桩点个数）。"""
    lines = text.splitlines(keepends=True)
    out = []
    inserted = {name: 0 for name in SLOTS}
    macro_hits = {name: 0 for name, _, _ in MACRO_CHECKS}
    for line, in_macro in macro_lines(lines):
        if in_macro:
            stripped = line.rstrip("\r\n")
            if MACRO_CHECKS[0][1].match(stripped):
                # `#define N6_CHARGE(...) do { \` 后面立刻自增。
                out.append(line)
                out.append(f"    probe_counts[{SLOT_INDEX['charge']}]++; \\\n")
                macro_hits["charge"] += 1
                inserted["charge"] += 1
                continue
            if MACRO_CHECKS[1][1].match(stripped):
                out.append(line)
                out.append(f"    probe_counts[{SLOT_INDEX['invalid_check']}]++; \\\n")
                macro_hits["invalid_check"] += 1
                inserted["invalid_check"] += 1
                continue
            if MACRO_CHECKS[2][1].match(stripped):
                # `N6_HOST` 与 `N6_HOST_IN` 都调 `n3_region_v2_host`，在调用前自增。
                out.append(f"    probe_counts[{SLOT_INDEX['host_call']}]++; \\\n")
                macro_hits["host_call"] += 1
                inserted["host_call"] += 1
            out.append(line)
            continue
        for name, pattern in LINE_CHECKS:
            if pattern.search(line):
                out.append(f"probe_counts[{SLOT_INDEX[name]}]++;\n")
                inserted[name] += 1
                break
        out.append(line)
    for name, _, expected in MACRO_CHECKS:
        if macro_hits[name] != expected:
            raise ValueError(f"宏插桩点 {name} 命中 {macro_hits[name]} 处，期望 {expected} 处")
    names = "".join(f'    "{name}",\n' for name in SLOTS)
    return PROLOGUE % {"slots": len(SLOTS), "names": names} + "".join(out), inserted


def matching_paren(text, start):
    """`start` 指向 `(`；返回配对的 `)` 之后的下标。"""
    depth = 0
    index = start
    while index < len(text):
        char = text[index]
        if char == "(":
            depth += 1
        elif char == ")":
            depth -= 1
            if depth == 0:
                return index + 1
        index += 1
    raise ValueError("括号不配对")


FAULT = re.compile(
    r"return n3_region_v2_fault\(ctx, (N6_OVERFLOW|N6_DIVIDE_ZERO|N6_OUT_OF_BOUNDS|N3_INVALID_LOCATION|N6_OVERLAPPING),"
)


def macro_spans(text):
    """返回文本中属于 `#define` 及其续行的字节区间列表，避免 `guards` 改写宏体。"""
    spans = []
    offset = 0
    for line, in_macro in macro_lines(text.splitlines(keepends=True)):
        end = offset + len(line)
        if in_macro:
            spans.append((offset, end))
        offset = end
    return spans


def guards(text, codes):
    """找出 `if (条件) return n3_region_v2_fault(ctx, <codes>, ...);` 形式的守卫。

    产出（语句起点，语句终点，条件文本）。条件里的括号用配对扫描，不用正则；
    跳过 `#define` 宏定义体。
    """
    macros = macro_spans(text)
    found = []
    for match in re.finditer(r"\bif \(", text):
        start = match.start()
        if any(lo <= start < hi for lo, hi in macros):
            continue
        open_index = text.index("(", start)
        close = matching_paren(text, open_index)
        condition = text[open_index + 1 : close - 1]
        body = text[close:]
        fault = FAULT.match(body.lstrip())
        if not fault or fault[1] not in codes:
            continue
        semicolon = text.index(";", close)
        found.append((start, semicolon + 1, condition))
    return found


def neutralise(text, ranges):
    """把若干 `if (条件) return 故障;` 守卫换成 `(void)(条件);`，保留条件求值。"""
    for start, end in sorted(ranges, reverse=True):
        open_index = text.index("(", start)
        close = matching_paren(text, open_index)
        condition = text[open_index + 1 : close - 1]
        text = text[:start] + f"(void)({condition});" + text[end:]
    return text


def neutralise_world_status(text):
    """让 `N6_STATUS` 与 `N6_CHECK` 不再返回：在宏定义之后重定义成无返回版本。

    两个宏都在生成函数之前定义，函数体里的展开按重定义后的版本来，所以这一处
    文本替换等于关掉所有世界读写的见证/安装号校验与槽号检查。`N6_CHECK` 的原
    宏体声明了 `slot_index` 供条件里的 `&slot_index` 用，替换版要照留。
    """
    overrides = (
        "#undef N6_STATUS\n"
        "#define N6_STATUS(expr, site, ordinal) do { (void)(expr); } while (0)\n"
        "#undef N6_CHECK\n"
        "#define N6_CHECK(expr, site, ordinal) do { uint32_t slot_index; (void)(expr); (void)slot_index; } while (0)\n"
    )
    marker = "\nN6_EXPORT "
    assert marker in text, "生成的托管区域 C 里找不到 N6_EXPORT 入口"
    head, _, tail = text.partition(marker)
    return head + "\n" + overrides + marker.lstrip("\n") + tail


def ablation(text, name):
    """按类别把检查关掉：把守卫换成「求值但不返回」，其余一字不动。

    生成器把每个检查写成 statement 级的 `if (条件) return n3_region_v2_fault(...);`。
    换成 `(void)(条件);` 之后条件里的求值（`__builtin_*_overflow` 写结果、`array_index`
    填元素等）照常发生，只是不再报错返回。
    """
    if name == "charge":
        variant, count = re.subn(r"^\s*N6_CHARGE\(\d+,\s*\d+,\s*\d+\);\s*$\n?", "", text, flags=re.M)
        return variant, f"{count} 处计费"
    if name == "world_check":
        ranges = [(start, end) for start, end, _ in guards(text, {"N3_INVALID_LOCATION", "N6_OVERLAPPING"})]
        return (
            neutralise_world_status(neutralise(text, ranges)),
            f"{len(ranges)} 处位置有效性/重叠检查，另关 N6_STATUS 与 N6_CHECK",
        )
    codes = {
        "overflow": {"N6_OVERFLOW"},
        "bounds": {"N6_OUT_OF_BOUNDS"},
        "divide_zero": {"N6_DIVIDE_ZERO"},
    }[name]
    kind = {"overflow": "溢出", "bounds": "越界", "divide_zero": "除零"}[name]
    ranges = [(start, end) for start, end, _ in guards(text, codes)]
    return neutralise(text, ranges), f"{len(ranges)} 处{kind}检查"


def build_counters(text, outdir):
    rewritten, inserted = instrument(text)
    path = outdir / "count.c"
    path.write_text(rewritten, encoding="utf-8", newline="")
    print(
        f"count.c: {sum(inserted.values())} 个插桩点 "
        + " ".join(f"{name}={count}" for name, count in inserted.items() if count)
    )


def build_upper(text, outdir):
    everything = text
    for name, why in UPPER:
        variant, detail = ablation(text, name)
        path = outdir / f"upper_{name}.c"
        path.write_text(variant, encoding="utf-8", newline="")
        print(f"{path.name}: {why}，{detail}")
        everything, _ = ablation(everything, name)
    path = outdir / "upper_all.c"
    path.write_text(everything, encoding="utf-8", newline="")
    print(f"{path.name}: 以上各类一起关")


def main():
    if len(sys.argv) != 3:
        raise SystemExit("用法：python3 native/region_probe/variants.py <hosted.c> <输出目录>")
    source, outdir = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
    outdir.mkdir(parents=True, exist_ok=True)
    text = source.read_text(encoding="utf-8")
    build_counters(text, outdir)
    build_upper(text, outdir)


if __name__ == "__main__":
    main()
