"""从两份已链接的执行形构建封闭或可替换的宿主原生程序。"""
import argparse
import os
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=['sealed-only', 'patch-capable'])
    for option in ('out', 'base', 'release', 'host', 'runtime', 'llvm'):
        parser.add_argument('--' + option, type=Path, required=True)
    parser.add_argument('--alternate', type=Path)
    parser.add_argument('--deps', type=Path, action='append')
    args = parser.parse_args()
    native = Path(__file__).resolve().parent
    env = os.environ.copy()
    variants = [('base', args.base, 'N6_LINKED')]
    if args.mode == 'patch-capable':
        if args.alternate is None:
            parser.error('可替换构建需要替代执行形')
        variants.append(('alt', args.alternate, 'N6_ALTERNATE'))
    objects = []
    for variant, spec, key in variants:
        directory = args.out.resolve() / variant
        subprocess.run([args.release / 'examples/reemit', spec, directory, variant], check=True)
        subprocess.run([sys.executable, native / 'hot_lto.py', '--llvm', args.llvm,
                        '--host', args.host, '--runtime', args.runtime, '--source', directory / 'program.ll',
                        '--out', directory], check=True)
        env[key] = str(directory / 'linked.json')
        objects.extend(['-C', f'link-arg={directory / "region.o"}'])
    args_list = ['rustc', '--edition=2024', '-O', native / 'linked_main.rs', '--extern',
                 f'faux_native={args.release / "libfaux_native.rlib"}', *objects]
    for directory in args.deps or [args.release / 'deps']:
        args_list.extend(['-L', f'dependency={directory}'])
    if len(variants) == 2:
        args_list.extend(['--cfg', 'patch_capable'])
    subprocess.run([*args_list, '-o', args.out / args.mode], env=env, check=True)


if __name__ == '__main__':
    main()
