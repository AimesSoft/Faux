"""核对带读表候选的镜像是否改变任何本体指令。"""
import argparse
import json
from pathlib import Path
import re
import subprocess

def machine(tool, image, names):
    symbols = ','.join('_' + name for name in sorted(names))
    text = subprocess.check_output([tool, '-dr', '--disassemble-symbols=' + symbols, image], text=True)
    regions, body = {}, None
    for line in text.splitlines():
        heading = re.fullmatch(r'[0-9a-f]+ <(_region\d+)>:', line)
        if heading:
            body = regions.setdefault(heading[1][1:], [])
        instruction = re.match(r'\s*[0-9a-f]+:\s+([0-9a-f]{8})\s', line)
        relocation = re.match(r'\s*[0-9a-f]+:\s+ARM64_RELOC_(\w+)\s+(\S+)', line)
        if body is not None and instruction:
            body.append(int(instruction[1], 16))
        if body is not None and relocation:
            body.append(relocation.groups())
    return regions


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('program', type=Path)
    parser.add_argument('artifacts', type=Path)
    parser.add_argument('script', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('modules', nargs='+')
    parser.add_argument('--objdump', default='/opt/homebrew/opt/llvm/bin/llvm-objdump')
    args = parser.parse_args()
    sealed, mixed = (args.output / name for name in ('sealed', 'patch-capable'))
    subprocess.run([args.program, 'emit', args.artifacts, args.script, sealed, *args.modules], check=True)
    subprocess.run([args.program, 'compare-mixed', args.artifacts, args.script, mixed,
                    '--baseline', args.artifacts, *args.modules], check=True)

    names = {f'region{index}' for index in json.loads((sealed / 'symbols.json').read_text()).values()}
    optimized, objects = [], []
    for directory in (sealed, mixed):
        source = directory / 'program.ll'
        opt = directory / 'program.opt.ll'
        obj = directory / 'program.o'
        command = ['clang', '-O3', '-Wno-override-module', source]
        subprocess.run([*command, '-S', '-emit-llvm', '-o', opt], check=True)
        subprocess.run([*command, '-c', '-o', obj], check=True)
        optimized.append({match[1]: re.sub(r'(!|#)\d+', r'\1编号', match[0])
                          for match in re.finditer(r'^define [^\n]*?@(\w+)\([^\n]*\n.*?^}',
                                                   opt.read_text(), re.M | re.S)})
        objects.append(machine(args.objdump, obj, names))
    ir_different = sorted(name for name in names
                          if not optimized[0].get(name) or optimized[0][name] != optimized[1].get(name))
    machine_different = sorted(name for name in names if not objects[0].get(name)
                               or objects[0][name] != objects[1].get(name))
    result = json.dumps(dict(regions=len(names), ir_different=ir_different,
                             machine_different=machine_different))
    (args.output / 'result.json').write_text(result + '\n')
    print(result)
    return bool(ir_different or machine_different)


if __name__ == '__main__':
    raise SystemExit(main())
