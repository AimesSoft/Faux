"""Faux conformance runner (Python 3, no third-party dependencies)."""
import argparse
import collections
import fnmatch
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
TARGET = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'compiler/target'))
DEFAULT = TARGET / 'release' / ('fauxc.exe' if os.name == 'nt' else 'fauxc')
RULES = {
    'interface-signature': '实现方法.*签名.*不符', 'duplicate-impl': '实现冲突', 'interface-bound': '不满足接口约束',
    'polymorphic-recursion': '多态递归的类型实参不同构',
    'polymorphic-projection': '无法证明实例有限：环上有关联类型投影',
    'polymorphic-dispatch': '无法证明实例有限：环上派发目标不定',
    'const-array-length-type': '数组长度的常量形参必须是 `i32`',
    'collection-save': '保存独立的集合.*clone', 'collection-loan': '共享的集合来源.*clone',
    'coverage': '没有覆盖|不穷尽', 'unreachable': '永远走不到|不可达',
    'guard-exit': 'else.*(退出|离开|走不到|结束|跳出)', 'loop-exit': '循环',
    'literal-range': '字面量.*(范围|越界|表示|放不下)|超出.*范围',
    'overlap': '重叠|可写实参指向了同一个位置', 'readonly': '只读|不能写|不可写',
    'conditional-place': '位置可能不存在|guard alias', 'exact-type': '类型.*相同|应当是.*实际|需要.*(得到|实际)',
    'unique-copy': '不能复制', 'after-move': '已经.*(交出|移走)',
    'queue-owned': '入队|任务.*(拥有|位置|inout)', 'build-effects': '常量.*(纯|世界)|阶段.*世界',
    'advice-return': '不能.*return', 'linear': '无法证明 `linear`', 'bool-condition': 'bool', 'missing-order': '先后.*(没有|不存在|找不到)|约束.*(没有|不存在|找不到)|找不到模块',
    'selector-count': '选中.*(多|两|2)|不止一|多处', 'ticket-escape': '票.*(返回|离开|逃逸)',
    'selector-paths': r'选中 2 处：body > if > then > lit 0；body > if > else > lit 0',
    'selector-empty': '实际选中 0 处',
    'binding-linear': r'不能证明每条正常路径恰好执行一次 `next\(\)`',
    'binding-replace': '绑定整句不能使用 `replace`',
    'capture-write': '左边不是一个可写的位置',
    'domain': '域.*(不能|不可|不许|只读|没有)|只读.*世界|不能.*世界|只能在模拟域',
    'argument-only': '实参|参数前', 'extension-default': '默认|初值', 'order-cycle': '成环|循环依赖|先后.*环', 'scope': '找不到名字', 'missing-target': '找不到可以打补丁的',
    'decimal-context': '小数.*类型|写出.*类型', 'overflow': '整数越界|溢出',
    'divide-zero': '除以零|除零', 'missing-place': '位置不存在', 'unwrap-none': 'none.*!',
    'array-bounds': '数组下标越界', 'missing-key': '映射的键不存在',
    'array-count': '数组定长', 'runner-only': '由运行器直接执行', 'fuel': '用完.*燃料|燃料耗尽', 'abandoned': '外壳放弃',
}


def matches(rule, message):
    return message == rule or re.search(RULES[rule], message) is not None


def field(snapshot, path):
    if path == 'saves':
        return [slot for entry in snapshot['log'] for slot in re.findall('已存档到「(.*?)」', entry)]
    value = snapshot
    for key in path.split('.'):
        value = value[int(key)] if isinstance(value, list) else value[key]
    return value


def equal(left, right):
    if isinstance(right, bool) or isinstance(left, bool):
        return left is right
    if isinstance(right, list):
        return isinstance(left, list) and len(left) == len(right) and all(map(equal, left, right))
    if isinstance(right, dict):
        return isinstance(left, dict) and left.keys() == right.keys() and all(equal(left[k], v) for k, v in right.items())
    return left == right


def verify(snapshot, expect):
    if 'reject' in expect:
        raise ValueError('未拒绝：' + str(snapshot))
    fault = snapshot['fault']
    if not equal(snapshot['frame'], expect['frame']) or bool(fault) != ('fault' in expect):
        raise ValueError(str(snapshot))
    if fault and (fault['frame'] != expect['frame'] or not matches(expect['fault'], fault.get('code') or fault['message'])):
        raise ValueError(str(snapshot))
    for key, value in expect['fields'].items():
        if not equal(field(snapshot, key), value):
            raise ValueError(f'{key} = {field(snapshot, key)!r}')


def expected_rejection(expect, returncode, stderr):
    if 'reject' in expect and returncode > 0:
        filename, line, rule = expect['reject']
        for where, number, message in re.findall(r'^(.+?):(\d+):\d+: (.+)$', stderr, re.M):
            if Path(where).name == filename and int(number) == line and matches(rule, message):
                return True
    return False


def standard_files(runner=None):
    # 显式运行器沿用补库时的宿主顺序。无可选库的源码树仍能跑普通程序。
    files = [runner] if runner else []
    files.append(ROOT / 'std/core.fox')
    shell = ROOT / 'std/shell.fox'
    if shell.is_file():
        files.append(shell)
    return files


def host_files(case, runner=None):
    return [*standard_files(runner), case / 'host.fox']


def session_library(compiler):
    names = {'darwin': ('libfaux_web.dylib', 'libfaux.dylib'),
             'win32': ('faux_web.dll', 'faux.dll')}.get(sys.platform, ('libfaux_web.so', 'libfaux.so'))
    current, legacy = (compiler.with_name(name) for name in names)
    return legacy if not current.is_file() and legacy.is_file() else current


def session_command(library, case, runner=None):
    return [sys.executable, HERE / 'session.py', library, case, *(['--runner', runner] if runner else [])]


def run(case, expect, options):
    mods = sorted(case.glob('mod_*.fox'))
    files = host_files(case, options.runner)
    args = shlex.split((case / 'run.txt').read_text())
    command = [str(options.fauxc), 'run', *files, *(arg for mod in mods for arg in ('--mod', mod)), *args]
    proc = subprocess.run(command, capture_output=True, text=True, timeout=options.timeout, cwd=case)
    if proc.returncode:
        if expected_rejection(expect, proc.returncode, proc.stderr):
            return
        raise ValueError(proc.stderr.strip() or f'退出码 {proc.returncode}')
    snapshot = json.loads(proc.stdout.strip().splitlines()[-1])
    verify(snapshot, expect)
    if (case / 'control.json').exists():
        command = ([str(options.session_driver), str(case)] if options.session_driver else
                   session_command(options.session_lib, case, options.runner))
        proc = subprocess.run(command, capture_output=True, text=True, timeout=options.timeout)
        if proc.returncode:
            raise ValueError(proc.stderr.strip() or f'会话驱动退出码 {proc.returncode}')
        checkpoints = json.loads(proc.stdout)
        operations = json.loads((case / 'control.json').read_text())
        if len(checkpoints) != 1 + sum(op != 'bad-load' for op in operations):
            raise ValueError('会话驱动没有返回全部检查点')
        for checkpoint in checkpoints:
            verify(checkpoint, expect)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('pattern', nargs='?', default='*', help='分类/用例 glob')
    parser.add_argument('--fauxc', type=Path, default=DEFAULT)
    parser.add_argument('--session-lib', type=Path)
    parser.add_argument('--runner', type=Path, help='向编译器和内置会话驱动显式提供运行器模块')
    parser.add_argument('--session-driver', type=Path, help='其他后端的会话适配器')
    parser.add_argument('--timeout', type=float, default=60)
    options = parser.parse_args()
    options.fauxc = options.fauxc.resolve()
    if options.runner:
        options.runner = options.runner.resolve(strict=True)
    options.session_lib = (options.session_lib or session_library(options.fauxc)).resolve()
    counts = collections.Counter()
    failed = 0
    for case in sorted(HERE.glob('*/*')):
        name = case.relative_to(HERE).as_posix()
        if not case.is_dir() or not fnmatch.fnmatchcase(name, options.pattern):
            continue
        counts[case.parent.name] += 1
        expect = None
        try:
            expect = json.loads((case / 'expect.txt').read_text())
            run(case, expect, options)
            print('PASS', name)
        except (ValueError, KeyError, IndexError, OSError, subprocess.SubprocessError) as error:
            print('FAIL', name, '\n  期望:', json.dumps(expect, ensure_ascii=False), '\n  实际:', error)
            failed += 1
    total = sum(counts.values())
    print(dict(counts), f'\n{total} cases: {total-failed} passed, {failed} failed')
    return int(not total or failed > 0)


if __name__ == '__main__':
    sys.exit(main())
