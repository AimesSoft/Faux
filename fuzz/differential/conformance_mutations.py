"""枚举快照内全部一致性用例，保留脚本、模组顺序和前端的独立判定。"""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess


def edits(text):
    yield 'identity', text + '\nfn differential_identity(value:i32) -> i32 { value }\n'
    pattern = r'//[^\n]*|"(?:\\.|[^"\\])*"|(?<![\w.])(?:[0-9]+|true|false)(?![\w.])'
    for match in re.finditer(pattern, text):
        token = match.group()
        if token.startswith(('//', '"')):
            continue
        replacement = {'true': 'false', 'false': 'true'}.get(token)
        if replacement is None:
            replacement = '1' if int(token) == 0 else '0'
        yield 'changed', text[:match.start()] + replacement + text[match.end():]
        break
    else:
        yield 'changed', text + '\nfn differential_value() -> i32 { false }\n'


def main():
    parser = argparse.ArgumentParser()
    for name in ('root', 'work', 'fauxc', 'fauxfront'):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    args.work.mkdir(parents=True, exist_ok=True)
    with (args.work / 'front.jsonl').open('w') as report:
        for script in sorted((args.root/'conformance').rglob('run.txt')):
            case = script.parent
            name = case.relative_to(args.root/'conformance')
            for kind, text in edits((case/'host.fox').read_text()):
                dest = args.work/kind/name
                shutil.copytree(case, dest)
                (dest/'host.fox').write_text(text)
                files = [args.root/'std/core.fox', args.root/'std/shell.fox', dest/'host.fox']
                for mod in sorted(dest.glob('mod_*.fox')):
                    files.extend(['--mod', mod])
                results = []
                for command in ([args.fauxc], [args.fauxfront, 'check']):
                    result = subprocess.run([*command,*files], capture_output=True, text=True, timeout=60)
                    results.append(result)
                row = dict(case=str(name), mutation=kind, codes=[result.returncode for result in results])
                if row['codes'] not in ([0,0],[1,1]): row['stderr'] = [result.stderr for result in results]
                print(json.dumps(row,ensure_ascii=False),file=report,flush=True)


if __name__ == '__main__': main()
