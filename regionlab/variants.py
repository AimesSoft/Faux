import json
import re
import subprocess
import sys
from pathlib import Path

from census import CORE, LLVM
from split import literal, render

CASES = {
    'math': ('math', 'kernel::tick', 'e19'), 'fields': ('fields', 'kernel::tick', 'e8'),
    'array': ('array', 'kernel::tick', 'e104'), 'calls': ('calls', 'kernel::tick', 'e34'),
    'advance_tide': ('demo', 'tidegarden.currents::advance_tide', 'e36'),
    'drift': ('demo', 'tidegarden.currents::drift', 'e146'),
    'absorb': ('demo', 'tidegarden.production::absorb', 'e89'),
    'shelter_at': ('demo', 'tidegarden.weather::shelter_at', 'e9'),
    'nearest_mote': ('demo', 'tidegarden.rays::nearest_mote', 'e15'),
    'harvest': ('demo', 'tidegarden.commands::harvest', 'e210')}
MODES = ['sealed', 'ideal', 'shared', 'hybrid', 'dedicated']
CASES['rare']=('demo','tidegarden.rays::nearest_mote','e40')
PAIRS={'same': [('e104','literal'),('e108','literal')], 'different':[('76','literal'),('e104','literal')],
       'mixed':[('e71','call'),('e104','literal')]}
for pair in PAIRS:
    CASES[pair]=('array','kernel::tick','e104')


def patch_call(blocks, owners, pc, primary):
    # 施用成功后把结果替换为常数一；不跳过原调用、计费或故障。
    subset = [label for label in owners if owners[label] == pc]
    target, = [match[1] for label in subset for match in re.finditer(
        r'call i32 @region\d+\(ptr %a0, ptr %a1, ptr %a2, ptr %a3, ptr (%v\d+),', blocks[label])]
    success, = [label for label in subset if re.search(r'^  br label %b\d+\s*$', blocks[label])]
    blocks[success] = f'  store i64 1, ptr {target}\n' + blocks[success]


def patch_read(blocks, owners, pc, primary):
    entry=blocks[primary[pc]]
    destination=re.search(r'i64 0, ptr (%v\d+), ptr %v\d+\)',entry)[1]
    success=int(re.search(r'br i1 %v\d+, label %b(\d+),',entry)[1])
    blocks[success]=f'  store i64 1, ptr {destination}\n'+blocks[success]


def build(case, trips=None, fixture=False):
    workload, name, key = CASES[case]
    folder = Path('products') / ('fixture' if fixture else workload)
    image = (folder / 'image.ll').read_text()
    module = name.split('::')[0]
    core = (CORE if workload == 'demo' else Path('bench-core') / workload) / (module + '.json')
    body = next(decl['body'] for decl in json.loads(core.read_text())['decls'] if decl['id']['name'] == name.split('::')[1])
    symbol, steps = json.loads((folder / 'map.json').read_text())[name]
    pc, = [pc for pc, (site, op) in enumerate(steps) if json.loads(site['node'])[1] == key and isinstance(op,dict) and ('Int' in op or 'Call' in op or case=='rare' and 'Read' in op)]
    if case in PAIRS:
        pc=[(next(index for index,(site,op) in enumerate(steps) if json.loads(site['node'])[1]==key and isinstance(op,dict) and ('Int' in op or 'Call' in op)),
             literal if change=='literal' else patch_call) for key,change in PAIRS[case]]
    if trips is not None and not fixture:
        limit = dict(math='e12', fields='e13', calls='e28', array='e90')[workload]
        original, = [op['Int'][1] for site,op in steps if json.loads(site['node'])[1]==limit and 'Int' in op]
        from split import reachable
        index, = [index for index, pc in enumerate(reachable(steps), 1) if json.loads(steps[pc][0]['node'])[1]==limit and 'Int' in steps[pc][1]]
        pattern = rf'(define i32 @region{symbol}\([^}}]+?\nb{index}:\n  store i64 ){original},'
        image, count = re.subn(pattern, lambda match:match[1]+str(trips)+',',image)
        assert count == 1
    output = Path('variants') / case / ('fixture' if fixture else str(trips or 'source'))
    output.mkdir(parents=True, exist_ok=True)
    report = {}
    for mode in MODES:
        text, layers = render(image,symbol,steps,body['nodes'],body['root'],pc,mode,patch_read if case=='rare' else patch_call if case=='calls' else literal)
        path = output / (mode+'.ll')
        path.write_text(text)
        obj = path.with_suffix('.o')
        subprocess.run([LLVM/'opt','-passes=default<O3>','-mtriple=arm64-apple-darwin','-mcpu=apple-m5',path,'-o',output/'working.bc'],check=True)
        subprocess.run([LLVM/'llc','-filetype=obj','-mcpu=apple-m5',output/'working.bc','-o',obj],check=True)
        subprocess.run(['xcrun','clang','-dynamiclib',obj,'-o',path.with_suffix('.dylib')],check=True)
        listing=subprocess.check_output([LLVM/'llvm-objdump','-h',obj],text=True)
        report[mode] = dict(layers=layers, image_text=int(re.search(r'__text\s+([\da-f]+)',listing)[1],16))
    (output/'sizes.json').write_text(json.dumps(report,indent=2))


if __name__=='__main__':
    for case in sys.argv[1:] or CASES:
        build(case)
