"""只给诊断镜像的通用分派加计数；用两个相同开局的前缀相减。"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ('optimized', 'spec', 'out', 'release', 'llvm'):
        parser.add_argument('--' + key, type=Path, required=True)
    args = parser.parse_args()
    directory = args.out.resolve()
    directory.mkdir(parents=True, exist_ok=True)
    text = args.optimized.read_text()
    text, sites = re.subn(r'^([^\n;]*?\b(?:call|invoke)\b[^\n]*@n6_world\()',
                          r'  call void @n6_count()\n\1', text, flags=re.M)
    (directory / 'count.ll').write_text(text + '\ndeclare void @n6_count()\n')
    (directory / 'count.c').write_text('#include <stdio.h>\nstatic unsigned long long calls;\n'
        'void n6_count(void){++calls;}\n__attribute__((destructor)) static void report(void){fprintf(stderr,"%llu\\n",calls);}\n')
    subprocess.run([args.llvm / 'llc', '-O3', '-relocation-model=pic', '-filetype=obj', 'count.ll', '-o', 'ir.o'], cwd=directory, check=True)
    subprocess.run(['clang', '-O2', '-c', 'count.c', '-o', 'count.o'], cwd=directory, check=True)
    executable = directory / 'count'
    subprocess.run(['rustc', '--edition=2024', '-O', '-L', f'dependency={args.release}/deps',
                    '--extern', f'faux_native={args.release}/libfaux_native.rlib',
                    '-C', f'link-arg={directory}/ir.o', '-C', f'link-arg={directory}/count.o',
                    Path(__file__).with_name('linked_main.rs'), '-o', executable],
                   env=dict(os.environ, N6_LINKED=str(args.spec.resolve())), check=True)
    def observe(frames):
        result = subprocess.run([executable, str(frames)], capture_output=True, check=True)
        if json.loads(result.stdout)['frame'] != frames:
            raise ValueError('统计窗口未提交全部帧')
        return int(result.stderr)
    start, end = observe(20), observe(120)
    print(json.dumps(dict(sites=sites, calls_20=start, calls_120=end, per_frame=(end-start)/100)))


if __name__ == '__main__':
    main()
