"""把同一 cargo 构建的宿主、运行时位码中的热访问闭包导入封闭岛。"""
import argparse
from pathlib import Path
import re
import subprocess


def region_abi(text):
    symbol = r'@(?:alternate_)?region\d+'
    text, definitions = re.subn(rf'^define i32 ({symbol}\(ptr) ',
                                r'define swiftcc i32 \1 swiftself ', text, flags=re.M)
    text, calls = re.subn(rf'\bcall i32 ({symbol}\(ptr) ',
                          r'call swiftcc i32 \1 swiftself ', text)
    if not definitions or not calls:
        raise ValueError('静态镜像缺少区域或直接入口')
    return text


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ('llvm', 'host', 'runtime', 'source', 'out'):
        parser.add_argument('--' + key, required=True, type=Path)
    args = parser.parse_args()
    args.out.mkdir(exist_ok=True, parents=True)

    def tool(name, *arguments):
        subprocess.run([args.llvm / name, *arguments], cwd=args.out, check=True)

    tool('llvm-link', args.host.resolve(), '--only-needed', args.runtime.resolve(), '-o', 'rust.bc')
    tool('opt', 'rust.bc', '-passes=internalize,globaldce', '-internalize-public-api-list=n6_hot', '-o', 'hot.bc')
    source = args.source.resolve()
    names = re.findall(r'^define \w+ @(\w+)\(', source.read_text(), re.M)
    tool('llvm-dis', 'hot.bc', '-o', 'hot.ll')
    host_ir = (args.out / 'hot.ll').read_text()
    definitions = re.findall(r'^define [^\n]*?@("[^"\n]+"|[^ (]+)\(', host_ir, re.M)
    access = [name.strip('"') for name in definitions if 'faux_runtime' in name and
              re.search(r'(?:15load_place_word|16store_place_word|15read_field_word|9component|7barrier)(?:17h|B\w*_|"?$)', name)]
    group = re.search(r'^define [^\n]*@n6_hot\([^\n]*? #(\d+)', host_ir, re.M)[1]
    attributes = re.search(r'^attributes #' + group + r' = \{(.*)\}', host_ir, re.M)[1]
    features = ' '.join(re.findall(r'"target-(?:cpu|features)"="[^"]+"', attributes))
    target = '\n'.join(re.findall(r'^target (?:datalayout|triple) = .*', host_ir, re.M))
    region_ir = re.sub(r'^(define [^\n]*) \{$', lambda m: m[1] + ' ' + features + ' {', region_abi(source.read_text()), flags=re.M)
    (args.out / 'target.ll').write_text(target + '\n' + region_ir)
    tool('llvm-link', 'target.ll', '--only-needed', 'hot.bc', '-o', 'joined.bc')
    tool('opt', 'joined.bc', '-passes=internalize,forceattrs,always-inline,default<O3>,verify',
         '-internalize-public-api-list=' + ','.join(names), '-force-attribute=n6_hot:alwaysinline',
         *['-force-attribute=' + name + ':alwaysinline' for name in access],
         '-S', '-o', 'optimized.ll')
    text = (args.out / 'optimized.ll').read_text()
    if re.search(r'\b(?:call|invoke)\b[^\n]*@n6_hot\(', text):
        raise ValueError('热入口未内联')
    for name in access:
        if re.search(r'\b(?:call|invoke)\b[^\n]*?@"?' + re.escape(name) + r'"?\(', text):
            raise ValueError('热访问未内联：' + name)
    tool('llc', '-O3', '-relocation-model=pic', '-filetype=obj', 'optimized.ll', '-o', 'region.o')


if __name__ == '__main__':
    main()
