import json
import re
import subprocess
import sys
from pathlib import Path

from c19 import CASES, DATA, MAC, SIG, WORK, generate
from c19_catalog import compile_object
from split import reachable, targets


def build(case):
    name, key, _ = CASES[case]
    package, function = name.split('::')
    decls = json.loads(Path('fixture-core', package+'.json').read_text())['decls']
    body = next(decl['body'] for decl in decls if decl['id']['name'] == function)
    parent = {edge['child']: node['key'] for node in body['nodes'] for edge in node['edges']}
    path = {'$entry', key}
    while key != body['root']:
        key = parent[key]
        path.add(key)
    number, steps = json.loads((DATA/'map.json').read_text())[name]
    pcs = reachable(steps)
    image = (DATA/'image.ll').read_text()
    impl = re.search(rf'define i32 @region{number}\([^\n]+\) \{{\n(.*?)\n\}}', image, re.S)[1]
    blocks = {int(label): text.strip() for label, text in re.findall(r'^b(\d+):\n(.*?)(?=^b\d+:\n|\Z)',impl,re.S|re.M)}
    owners = {index:index for index in range(1,len(pcs)+1)}
    for label in list(owners):
        pending = targets(blocks[label])
        while pending:
            child = pending.pop()
            if child not in owners:
                owners[child] = label
                pending.extend(targets(blocks[child]))
    assert set(owners) == set(blocks)-{0}
    init = ''; offset = 6
    for var,count in re.findall(r'(%v\d+) = alloca i64(?:, i64 (\d+))?',blocks[0]):
        init += f'  {var} = getelementptr i64,ptr %frame,i64 {offset}\n'; offset += int(count or 1)
    for index in range(6):
        init += f'  %addr{index} = getelementptr i64,ptr %frame,i64 {index}\n  %a{index} = load ptr,ptr %addr{index}\n'
    folder = WORK/case
    native = ''.join(f'declare i32 @{symbol}({SIG})\n' for symbol in re.findall(r'^define i32 @(region\d+)\(',image,re.M))
    module = generate(case,'whole'); start = module.index('@steps = internal constant'); prefix,table = module[:start],module[start:]
    entries = list(re.finditer(r'ptr @handler\d+,ptr @args\d+',table)); assert len(entries)==len(pcs)
    edits = []; width = 24
    for first in range(1,len(pcs)+1,width):
        window = range(first,min(first+width,len(pcs)+1)); members = {label for label,owner in owners.items() if owner in window}
        exits = {dest for label in members for dest in targets(blocks[label]) if dest not in members}
        assert exits <= set(range(1,len(pcs)+1))
        native += f'define i32 @slice{first}(ptr %frame,ptr %args) {{\nentry:\n'+init
        native += '  %config = ptrtoint ptr %args to i64\n  %offset = trunc i64 %config to i8\n  switch i8 %offset,label %invalid ['+' '.join(f'i8 {label-first},label %b{label}' for label in window)+']\ninvalid:\n  unreachable\n'
        for label in sorted(members):
            text = re.sub(r'label %b(\d+)',lambda m:'label %test'+m[1] if int(m[1]) in window else m[0],blocks[label]); native += f'b{label}:\n  {text}\n'
        for label in window:
            native += f'test{label}:\n  %bit{label} = and i64 %config,{1<<(8+label-first)}\n  %outside{label} = icmp ne i64 %bit{label},0\n  br i1 %outside{label},label %b{label},label %exit{label}\nexit{label}:\n  ret i32 {label+15}\n'
        for label in sorted(exits): native += f'b{label}:\n  ret i32 {label+15}\n'
        native += '}\n'; prefix += f'declare i32 @slice{first}(ptr,ptr)\n'
        enabled = [label for label in window if json.loads(steps[pcs[label-1]][0]['node'])[1] not in path]
        mask = sum(1<<(8+label-first) for label in enabled)
        for label in enabled:
            entry = entries[label-1]; edits.append((entry.start(),entry.end(),f'ptr @slice{first},ptr inttoptr (i64 {mask+label-first} to ptr)'))
    for left,right,text in reversed(edits): table = table[:left]+text+table[right:]
    (folder/'path-native.ll').write_text(native); (folder/'path-table.ll').write_text(prefix+table)
    compile_object(native, folder/'path-native.o'); compile_object(prefix+table,folder/'path.o')
    subprocess.run(['clang','-O3',*(['-dynamiclib'] if MAC else ['-shared','-fPIC','-Wl,-Bsymbolic']),folder/'path.o',folder/'path-native.o','c19.c','-o',folder/'path.dylib'],check=True)
    return dict(fragments=(len(pcs)+width-1)//width,native_steps=len(edits),path_steps=len(pcs)-len(edits))


if __name__=='__main__':
    print(json.dumps({case:build(case) for case in sys.argv[1:] or CASES},indent=2))
