"""按实际前端诊断或同一制品装载分歧缩小用例，并重新记录最终命令。"""
import json
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

from lean import reduce_case

root, target, output = map(Path, sys.argv[1:])
cases = [('002','values/collection-clone','operand use'),('003','patches/loop-exits','找不到名字 `continue`'),
         ('004','patches/host-return','尚未检查带语句的块表达式'),('005','patches/loop-exits','尚未检查嵌套表达式选择器')]
for number, name, signature in cases:
    source = root/'mutations/changed'/name
    original = [(path.name,path.read_text()) for path in [source/'host.fox',*sorted(source.glob('mod_*.fox'))]]
    destination = output/number
    destination.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(dir='/tmp') as temporary:
        work = Path(temporary)
        def probe(files):
            records = []
            def run(command):
                result = subprocess.run(command,cwd=work,text=True,capture_output=True,timeout=10)
                records.append(dict(command=shlex.join(map(str,command)),code=result.returncode,stdout=result.stdout,stderr=result.stderr))
                return result
            args=[]
            for index,(filename,text) in enumerate(files):
                (work/filename).write_text(text)
                args.extend(['--mod',filename] if index else [filename])
            if number!='002':
                rust=run([target/'fauxc',*args]); lean=run([root/'formal-front/.lake/build/bin/fauxfront','check',*args])
                return rust.returncode==0 and lean.returncode in (1,3) and signature in lean.stderr,records
            std=[root/'std/core.fox',root/'std/shell.fox']; script=work/'script.json'
            script.write_text('{"frames":1,"inputs":[],"budget":10000000,"fuel":5000000,"depth":1024}')
            rust=run([target/'fauxc','run',*std,*args,'--frames','1','--dump'])
            if rust.returncode: return False,records
            emitted=run([target/'fauxc','emit',*std,*args,'-o',str(work)])
            if emitted.returncode or files[0][1].split()[1]!='sample': return False,records
            pipeline=run([target/'faux-pipeline',work,script,'std.core','std.shell','sample','--mods'])
            lean=run([root/'formal/.lake/build/bin/fauxcore',script,'sample.json','std.core.json','std.shell.json'])
            return pipeline.returncode==0 and lean.returncode!=0 and signature in lean.stderr,records
        assert probe(original)[0],number
        reduced=reduce_case(original,lambda files:probe(files)[0]); valid,records=probe(reduced); assert valid
        for filename,text in reduced: (destination/filename).write_text(text)
        (destination/'original.json').write_text(json.dumps(original,ensure_ascii=False))
        (destination/'outputs.json').write_text(json.dumps(records,ensure_ascii=False,indent=2))
        if number=='002':
            for filename in ('script.json','sample.json'): (destination/filename).write_bytes((work/filename).read_bytes())
        commands = [record['command'].replace(str(root),'"$snapshot"').replace(str(target),'"$target"').replace(str(work),'"$work"') for record in records]
        text='#!/bin/sh\nset -eu\nsnapshot=$1; target=$2; case_dir=$(cd "$(dirname "$0")" && pwd); work=$(mktemp -d /tmp/faux-repro.XXXXXX)\ncd "$work"\ncp "$case_dir"/*.fox .\n'
        if number=='002':text+='cp "$case_dir/script.json" .\n'
        (destination/'repro.sh').write_text(text+'\n'.join(commands)+'\n')
