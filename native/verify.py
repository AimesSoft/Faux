import hashlib
import ctypes
import json
import os
from pathlib import Path
import random
import re
import statistics
import subprocess
import tempfile

os.chdir(Path(__file__).resolve().parent)
target = Path('/tmp/N6-target')
os.environ['CARGO_TARGET_DIR'] = str(target)
out = Path('generated')
out.mkdir(exist_ok=True)
roots = ('math', 'calls', 'fields')
modes = ('sealed-only', 'patch-capable')
host = subprocess.check_output(['clang', '-print-target-triple'], text=True).strip()

def run(*args):
    return subprocess.check_output(args, text=True).strip()

def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()

def ir_body(text, name):
    body = re.search(r'^define [^\n]*@' + name + r'\([^\n]*\n[\s\S]*?^}', text, re.M)
    assert body, name
    # 属性内容也要比较，不能只对照模块局部的编号。
    attrs = dict(re.findall(r'^attributes #(\d+) = (.*)$', text, re.M))
    return re.sub(r'#(\d+)', lambda match: attrs[match[1]], body[0])

def machine(image, name):
    text = run('xcrun', 'llvm-objdump', '-d', '--symbolize-operands', image)
    match = re.search(r'<_' + name + r'>:\n([\s\S]*?)(?=\n\s*\n|\Z)', text)
    assert match, name
    rows = []
    for line in match[1].splitlines():
        inst = re.match(r'\s*[0-9a-f]+:\s+([0-9a-f]{8})\s+(.*)', line)
        if not inst:
            assert line.strip().endswith(':'), line
            continue
        word, asm = inst.groups()
        if re.match(r'bl\s', asm):
            # 链接器已填入相对距离；保留解析出的直接目标。
            callee = re.search(r'<([^>]+)>', asm)
            assert callee, asm
            rows.append('bl ' + callee[1])
        else:
            rows.append(word)
    assert rows, name
    return rows

run('cargo', 'build', '--offline', '--locked')
revision = '1f1b526862ae5bea2e05597f5ee9f1e1315e80dd'
snapshot = tempfile.TemporaryDirectory(prefix='N6-oracle-', dir='/tmp')
manifest = Path(snapshot.name)/'compiler/Cargo.toml'
archive = subprocess.check_output(['git','-C','..','archive',revision,'compiler'])
subprocess.run(['tar','-x','-C',snapshot.name],input=archive,check=True)
run('cargo','test','--offline','--locked','--config',f'paths=["{manifest.parent}"]')
run('cargo', 'build', '--offline', '--locked', '--manifest-path', manifest, '--bin', 'fauxc')
run('rustc', '-O', '../bench/native.rs', '-o', out/'rust')
proof = {}
images = {}
for mode in modes:
    path = out/mode
    run(target/'debug/faux-native', mode, host, path)
    ll = path/'islands.ll'
    for source in ('driver.c', ll):
        stem = Path(source).stem
        run('clang', '-O3', '-S', '-emit-llvm', source, '-o', path/(stem+'.opt.ll'))
        run('clang', '-O3', '-c', source, '-o', path/(stem+'.o'))
    run('clang', path/'driver.o', path/'islands.o', '-o', path/'run')
    ios = path/'ios'
    run(target/'debug/faux-native', mode, 'arm64-apple-ios', ios)
    run('xcrun', '--sdk','iphoneos','clang', '-target', 'arm64-apple-ios', '-O3', '-c', ios/'islands.ll', '-o', ios/'islands.o')
    metadata = run('otool', '-l', ios/'islands.o')
    assert 'LC_VERSION_MIN_IPHONEOS' in metadata or re.search(r'platform\s+(?:IOS|iOS|2)\b', metadata), metadata
    symbols = run('nm', path/'run')
    assert ('_math_alternate' in symbols) == (mode == 'patch-capable')
    images[mode] = path/'run'
    proof[mode] = {}
    for kernel in roots:
        for symbol, unit in [(kernel,'islands'), ('run_'+kernel,'driver')]:
            ir = ir_body((path/(unit+'.opt.ll')).read_text(), symbol)
            words = machine(path/'run', symbol)
            proof[mode][symbol] = [digest(ir),digest(' '.join(words)),len(words)]
assert proof[modes[0]] == proof[modes[1]], proof

experiment = out/'reuse'
run(target/'debug/faux-native','reuse-experiment',host,experiment)
reuse = json.loads((experiment/'reuse.json').read_text())
assert reuse['available'] == {'math':False,'calls':False,'fields':True,**{root+'_alternate':True for root in roots}}
old = out/'patch-capable/islands.ll'
def shared(source):
    library = source.with_suffix('.dylib')
    run('clang','-O3','-dynamiclib',source,'-o',library)
    return ctypes.CDLL(str(library.resolve()))
before = shared(old)
after = shared(experiment/'changed.ll')
for root in roots:
    observed = []
    for seed in range(1,18):
        original = getattr(before,root)(seed)
        rebuilt = getattr(after,root)(seed)
        alternate = getattr(before,root+'_alternate')(seed,1 if root=='fields' else 19)
        assert alternate == rebuilt
        observed.append(original != rebuilt)
    assert any(observed) == (root!='fields')

images['Rust'] = out/'rust'
count = 34000
timings = {}
prefixes = {}
shuffle = random.Random(6)
for kernel in roots:
    prefix = []
    for frames in range(1,18):
        state = json.loads(run(target/'debug/fauxc','run','--frames',str(frames),'--dump','../bench/faux/common.fox',f'../bench/faux/{kernel}.fox').splitlines()[-1])
        assert (state['fault'],state['frame'],state['resources']['out']['turn']) == (None,frames,frames)
        total = state['resources']['out']['total']
        for image in images.values():
            assert int(run(image,kernel,str(frames)).split()[1]) == total
        prefix.append(total)
    prefixes[kernel] = prefix
    trials = {key:[] for key in images}
    for repeat in range(7):
        order = list(images)
        shuffle.shuffle(order)
        for key in order:
            ns, total = map(int, run(images[key],kernel,str(count)).split())
            assert total == prefix[-1]*(count//17)%1000003
            trials[key].append(ns)
    timings[kernel] = {key:{'ns':ns,'us_per_unit':statistics.median(ns)/count/1000} for key,ns in trials.items()}
probe=run('python3','probe/run.py')
report = dict(host=host,clang=run('clang','--version'),rustc=run('rustc','-V'),oracle=revision,probe=probe,reuse=reuse,count=count,proof=proof,prefixes=prefixes,timings=timings)
Path('results.json').write_text(json.dumps(report,indent=2)+'\n')
for kernel in roots:
    print(kernel, {key:round(value['us_per_unit'],3) for key,value in timings[kernel].items()})
