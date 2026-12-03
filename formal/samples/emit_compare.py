"""逐帧对照 Lean 参考实现（fauxcore）与 Rust 参考机（fauxc）。

用法：
    python formal/samples/emit_compare.py <fauxc 路径> [--standalone]

对每个 conformance/<类>/<用例>/（有 run.txt 与 expect.txt）：

1. 用 `fauxc emit` 把 std + 宿主 + 模组发射到临时目录。
2. emit 失败：expect.txt 里有 reject 且 stderr 的 (文件,行,规则) 对得上 →
   `前端按预期拒绝`；否则 `未发射`。
3. emit 成功但 expect.txt 有 reject：前端没有拒绝，于是比较*装载期*拒绝——
   Rust 侧 `fauxc run ... --frames 0`（触发 Rust 的装载期实例检查），
   Lean 侧用 frames=0 的脚本启动 fauxcore。两侧都拒绝 → `装载按预期拒绝`；
   任一侧装载 → `未按预期拒绝`。
4. 否则逐检查点比较：
   - Lean：一个脚本 JSON（frames/typedInputs/setup/control），stdout 每行一个快照。
   - Rust：有 control.json 时走 `python conformance/session.py <faux_web.dll> <用例目录>`；
     否则对 k=1..N 跑 `fauxc run ... --frames k --dump` 取最后一行 JSON 快照
     （N==0 时只跑 --frames 0）；快照带故障就停。
   - 用 `conformance/run.py` 的 `equal` 比较语义投影
     （故障只取 kind/frame/segment/semanticSite{decl,key,path,operation}）。

每个用例打印 `<状态> <用例> <详情>`，最后打印 `dict(counts)`；
状态不在 {逐帧一致, 前端按预期拒绝, 装载按预期拒绝} 时退出码非零。
"""
import argparse
from collections import Counter
import fnmatch
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile

FORMAL = Path(__file__).resolve().parents[1]
ROOT = FORMAL.parent
SUITE = ROOT / 'conformance'
TMPROOT = Path(tempfile.mkdtemp(prefix='emit_compare-'))
STD_NAMES = ['core.fx', 'shell.fx']
STANDARD = [FORMAL.parent / 'std' / name for name in STD_NAMES]
SCRIPT_DEFAULTS = {'inputs': [], 'budget': 10000000, 'fuel': 5000000, 'depth': 1024}
allowed = {'逐帧一致', '前端按预期拒绝', '装载按预期拒绝'}

sys.path.insert(0, str(SUITE))
sys.dont_write_bytecode = True
from run import equal, matches  # noqa: E402


def rule_matches(rule, message):
    """`conformance/run.py` 的 `matches`；未知规则名当作不匹配，避免整条用例崩成脚本异常。"""
    try:
        return matches(rule, message)
    except KeyError:
        return message == rule


def semantic(snapshot):
    """按规范比较：故障只取 kind,frame,segment,semanticSite；消息与源码坐标不参与。"""
    def fault(record):
        if record is None:
            return None
        site = record['semanticSite']
        return {'kind': record['kind'], 'frame': record['frame'], 'segment': record['segment'],
                'site': {key: site[key] for key in ('decl', 'key', 'path', 'operation')}}
    return {**snapshot,
            'fault': fault(snapshot['fault']),
            'viewErrors': [fault(record) for record in snapshot['viewErrors']]}


def child_env():
    """子进程一律用 UTF-8：Windows 默认 GBK 会让中文 stderr/stdout 解码失败。"""
    env = dict(os.environ)
    env['PYTHONUTF8'] = '1'
    env['PYTHONIOENCODING'] = 'utf-8'
    return env


def run(args, timeout=600):
    return subprocess.run([str(arg) for arg in args], capture_output=True, text=True,
                          encoding='utf-8', errors='replace', timeout=timeout, env=child_env())


def first_line(text):
    lines = [line for line in text.strip().splitlines() if line.strip()]
    return lines[0] if lines else ''


def last_line(text):
    lines = [line for line in text.strip().splitlines() if line.strip()]
    return lines[-1] if lines else ''


def last_snapshot(stdout):
    """fauxc 的 --dump 输出里最后一个 JSON 快照（前面可能夹着 `null` 之类的行）。"""
    for line in reversed(stdout.splitlines()):
        line = line.strip()
        if not line.startswith('{'):
            continue
        try:
            return json.loads(line)
        except json.JSONDecodeError:
            continue
    return None


def workdir_for(case):
    path = TMPROOT / case.relative_to(SUITE).as_posix().replace('/', '_')
    shutil.rmtree(path, ignore_errors=True)
    path.mkdir(parents=True, exist_ok=True)
    return path


def case_files(case):
    files = [case / 'host.fx', *sorted(case.glob('mod_*.fx'))]
    sources = [files[0], *(arg for mod in files[1:] for arg in ['--mod', mod])]
    return files, sources


def artifacts_for(files, work):
    """制品顺序沿用旧脚本：宿主包在前，其余发射出来的 JSON 插在其后。"""
    modules = [re.search(r'^module\s+([\w.]+)', file.read_text(encoding='utf-8'), re.M)[1]
               for file in files]
    artifacts = [work / (pkg + '.json') for pkg in modules]
    artifacts[1:1] = sorted(set(work.glob('*.json')) - set(artifacts))
    return artifacts


def parse_run_txt(case):
    """把 run.txt 拆成 (帧数, --call, [--input…], 其余参数)。"""
    text = (case / 'run.txt').read_text(encoding='utf-8')
    args = shlex.split(text)
    frames, call, inputs, rest = 60, None, [], []
    index = 0
    while index < len(args):
        arg = args[index]
        if arg == '--frames' and index + 1 < len(args):
            frames = int(args[index + 1]); index += 2
        elif arg == '--call' and index + 1 < len(args):
            call = args[index + 1]; index += 2
        elif arg == '--input' and index + 1 < len(args):
            inputs.append(args[index + 1]); index += 2
        elif arg == '--dump':
            index += 1
        else:
            rest.append(arg); index += 1
    return frames, call, inputs, rest


def session_args(call, inputs):
    extra = []
    if call is not None:
        extra.extend(['--call', call])
    for item in inputs:
        extra.extend(['--input', item])
    return extra


def lean_script(case, frames, call, inputs, missing):
    """把 run.txt 的会话选项翻译成 fauxcore 的 Script JSON。

    `control` 里的 "bad-load" 必须写成对象 `{"load": {"artifacts": [...]}}`
    （裸数组会报 “object expected”），指向一个不存在的制品路径。
    """
    typed = [[] for _ in range(frames)]
    for item in inputs:
        frame, ty, value = item.split(':', 2)
        index = int(frame)
        while len(typed) <= index:
            typed.append([])
        typed[index].append({'type': ty, 'value': json.loads(value)})
    while len(typed) < frames:
        typed.append([])
    script = dict(SCRIPT_DEFAULTS, frames=frames)
    if inputs:
        script['typedInputs'] = typed
    if call is not None:
        script['setup'] = call
    control = case / 'control.json'
    if control.exists():
        operations = []
        for operation in json.loads(control.read_text(encoding='utf-8')):
            if operation == 'bad-load':
                operations.append({'load': {'artifacts': [str(missing)]}})
            else:
                operations.append(operation)
        script['control'] = operations
    return script


def rust_snapshots(options, case, std, sources, frames, call, inputs, rest):
    """Rust 侧检查点：N==0 只取初始快照；否则逐帧前缀取 `--frames k --dump` 的最后一行。"""
    extra = session_args(call, inputs)
    if frames == 0:
        proc = run([options.compiler, 'run', *std, *sources, *rest, *extra, '--frames', '0', '--dump'])
        if proc.returncode:
            return None, first_line(proc.stderr) or f'退出码 {proc.returncode}'
        snapshot = last_snapshot(proc.stdout)
        if snapshot is None:
            return None, '参考机没有打印快照'
        return [snapshot], ''
    snapshots = []
    for count in range(1, frames + 1):
        proc = run([options.compiler, 'run', *std, *sources, *rest, *extra,
                    '--frames', str(count), '--dump'])
        if proc.returncode:
            return None, f'第 {count} 帧前缀：' + (first_line(proc.stderr) or f'退出码 {proc.returncode}')
        snapshot = last_snapshot(proc.stdout)
        if snapshot is None:
            return None, f'第 {count} 帧前缀没有快照'
        snapshots.append(snapshot)
        if snapshot['fault']:
            break
    return snapshots, ''


def compare_snapshots(reference, actual):
    """逐检查点比较，返回 (状态, 详情)。"""
    for index in range(max(len(reference), len(actual))):
        if index >= len(reference) or index >= len(actual):
            return '帧不同', f'检查点数不同：Rust={len(reference)} Lean={len(actual)}'
        if not equal(semantic(reference[index]), semantic(actual[index])):
            left = json.dumps(semantic(reference[index]), ensure_ascii=False, sort_keys=True)
            right = json.dumps(semantic(actual[index]), ensure_ascii=False, sort_keys=True)
            return '帧不同', f'检查点 {index + 1}：Rust={left[:1200]} Lean={right[:1200]}'
    return '逐帧一致', ''


def compare(case, options):
    files, sources = case_files(case)
    expect = json.loads((case / 'expect.txt').read_text(encoding='utf-8'))
    std_emit = [] if options.standalone else STANDARD
    std = STANDARD
    work = workdir_for(case)

    # 1. 前端发射。
    emit = run([options.compiler, 'emit', *std_emit, *sources, '-o', work])
    if emit.returncode:
        if 'reject' in expect:
            name, line, rule = expect['reject']
            if any(Path(path).name == name and int(number) == line and rule_matches(rule, message)
                   for path, number, message in re.findall(r'^(.+?):(\d+):\d+: (.+)$', emit.stderr, re.M)):
                return '前端按预期拒绝', ''
        return '未发射', first_line(emit.stderr) or f'退出码 {emit.returncode}'

    # 2. 期望前端拒绝但没拒绝：改比装载期拒绝。
    frames, call, inputs, rest = parse_run_txt(case)
    artifacts = artifacts_for(files, work)
    if 'reject' in expect:
        reference = run([options.compiler, 'run', *std, *sources, *rest, *session_args(call, inputs),
                         '--frames', '0'])
        script = work / 'load.json'
        script.write_text(json.dumps(dict(SCRIPT_DEFAULTS, frames=0)), encoding='utf-8')
        lean = run([options.lean, script, *artifacts])
        rust_rejects, lean_rejects = reference.returncode != 0, lean.returncode != 0
        if rust_rejects and lean_rejects:
            name, line, rule = expect['reject']
            rust_rule = any(Path(path).name == name and int(number) == line and rule_matches(rule, message)
                            for path, number, message in re.findall(r'^(.+?):(\d+):\d+: (.+)$',
                                                                   reference.stderr, re.M))
            lean_rule = any(rule_matches(rule, line) for line in lean.stderr.splitlines())
            if rust_rule and lean_rule:
                return '装载按预期拒绝', ''
            return '装载按预期拒绝', f'规则不符：rust={rust_rule} lean={lean_rule}'
        detail = []
        if not rust_rejects:
            detail.append('Rust 装载')
        if not lean_rejects:
            detail.append('Lean 装载')
        return '未按预期拒绝', '、'.join(detail) + f'（Rust={first_line(reference.stderr)}）'

    # 3. 逐帧 / 逐控制点比较。
    reference, error = None, ''
    if (case / 'control.json').exists():
        driver = SUITE / 'session.py'
        # 会话驱动要 compiler/web 产出的 cdylib；conformance/run.py 默认找 libfaux，两种名字都试。
        candidates = [options.compiler.with_name(name)
                      for name in ({'darwin': ['libfaux.dylib', 'libfaux_web.dylib'],
                                    'win32': ['faux.dll', 'faux_web.dll']}
                                   .get(sys.platform, ['libfaux.so', 'libfaux_web.so']))]
        library = next((path for path in candidates if path.exists()), None)
        if library is None:
            return '参考机未运行', f'缺少会话库：{" 或 ".join(map(str, candidates))}'
        proc = run([sys.executable, driver, library, case])
        if proc.returncode:
            return '参考机未运行', '会话驱动：' + (last_line(proc.stderr) or f'退出码 {proc.returncode}')
        try:
            reference = json.loads(proc.stdout)
        except json.JSONDecodeError:
            return '参考机未运行', '会话驱动没有打印 JSON'
    else:
        reference, error = rust_snapshots(options, case, std, sources, frames, call, inputs, rest)
        if reference is None:
            return '参考机未运行', error

    script = lean_script(case, frames, call, inputs, work / 'missing-artifact.json')
    script_path = work / 'script.json'
    script_path.write_text(json.dumps(script), encoding='utf-8')
    lean = run([options.lean, script_path, *artifacts])
    if lean.returncode:
        return 'Lean 未装载或执行', last_line(lean.stderr) or f'退出码 {lean.returncode}'
    snapshots = []
    for line in lean.stdout.splitlines():
        if not line.strip():
            continue
        try:
            snapshots.append(json.loads(line))
        except json.JSONDecodeError:
            return 'Lean 未装载或执行', 'stdout 不是每行一个快照：' + line[:300]
    return compare_snapshots(reference, snapshots)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('compiler', type=Path)
    parser.add_argument('--standalone', action='store_true',
                        help='仅发射宿主和模组；参考机仍使用标准库')
    parser.add_argument('--pattern', default='*',
                        help='只跑名字匹配该 glob 的用例（调试用，默认全部）')
    options = parser.parse_args()
    options.compiler = options.compiler.resolve(strict=True)
    options.lean = FORMAL / '.lake' / 'build' / 'bin' / ('fauxcore.exe' if sys.platform == 'win32'
                                                         else 'fauxcore')
    if not options.lean.exists():
        raise SystemExit(f'找不到 fauxcore：{options.lean}')
    counts = Counter()
    for case in sorted(path.parent for path in SUITE.glob('*/*/run.txt')):
        name = case.relative_to(SUITE).as_posix()
        if not fnmatch.fnmatchcase(name, options.pattern):
            continue
        try:
            status, detail = compare(case, options)
        except subprocess.TimeoutExpired as error:
            status, detail = '超时', str(error)[:300]
        except (OSError, ValueError, KeyError, IndexError, json.JSONDecodeError) as error:
            status, detail = '脚本异常', f'{type(error).__name__}: {error}'[:300]
        counts[status] += 1
        print(status, name, detail, flush=True)
        shutil.rmtree(TMPROOT / name.replace('/', '_'), ignore_errors=True)
    print(dict(counts), flush=True)
    shutil.rmtree(TMPROOT, ignore_errors=True)
    sys.exit(bool(set(counts) - allowed))


if __name__ == '__main__':
    main()
