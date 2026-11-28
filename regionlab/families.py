import collections
import hashlib
import json
import re
import subprocess
from pathlib import Path

from census import CORE, LLVM, trees
from split import render
from variants import CASES


def machine_size(module, directory):
    directory.mkdir(parents=True,exist_ok=True)
    ir = directory/'family.ll'
    ir.write_text(module)
    bc = directory/'family.bc'
    obj = directory/'family.o'
    subprocess.run([LLVM/'opt','-passes=default<O3>','-mtriple=arm64-apple-darwin','-mcpu=apple-m5',ir,'-o',bc],check=True)
    subprocess.run([LLVM/'llc','-mcpu=apple-m5','-filetype=obj',bc,'-o',obj],check=True)
    output = subprocess.check_output([LLVM/'llvm-objdump','-h',obj],text=True)
    size = int(re.search(r'__text\s+([\da-f]+)',output)[1],16)
    ir.unlink()
    bc.unlink()
    return size


def fragments(module, symbol, layers, root, lookup):
    labels = [f'k{lookup[key]}' for key in layers]
    results = {}
    for index, name in enumerate(labels + [f'k{lookup[root]}']):
        if index == len(labels):
            original='region'+str(symbol)
        else:
            original='part'+str(index)
        match=re.search(r'define (?:internal )?i32 @'+original+r'(\(.*?\n\})',module,re.S)
        body=match[1]
        body=re.sub(r'@slot(\d+)',lambda match:'@entry_'+labels[int(match[1])],body)
        body=re.sub(r'%(target|exit|leave)\d+',r'%\1',body)
        body=re.sub(r'\nleave\d+:',r'\nleave:',body)
        ident='original_'+name if index==0 else 'open_'+name+'_'+labels[index-1]
        results[ident]='define i32 @'+ident+body
    return results


def main():
    folder=Path('products/demo')
    base=(folder/'image.ll').read_text()
    mapping=json.loads((folder/'map.json').read_text())
    census=json.loads(Path('census.json').read_text())
    out=Path('families')
    sealed=machine_size(base,out/'sealed')
    names={name for workload,name,_ in CASES.values() if workload=='demo'}
    result={}
    for name, root, nodes, anchors, _ in trees():
        if name not in names:
            continue
        short=name.split('::')[-1]
        symbol,steps=mapping[name]
        lookup={node['key']:index for index,node in enumerate(nodes)}
        result[name]={}
        for strategy in ('shared','hybrid','dedicated'):
            all_bodies={}
            selected={}
            skipped={}
            for node in nodes:
                key=node['key']
                if key==root:
                    selected[key]=[]
                    continue
                try:
                    module,layers=render(base,symbol,steps,nodes,root,None,strategy,None,site_key=key)
                except ValueError as error:
                    skipped[key]=str(error)
                    continue
                assert layers and layers[0]==key
                bodies=fragments(module,symbol,layers,root,lookup)
                for ident,body in bodies.items():
                    assert ident not in all_bodies or all_bodies[ident]==body, (name,ident)
                    all_bodies[ident]=body
                selected[key]=list(bodies)
            result[name][strategy]={}
            for kind in ('all','anchor','call','boundary'):
                keys={node['key'] for node in nodes if kind=='all' or kind=='anchor' and node['key'] in anchors or
                      kind=='call' and isinstance(node['op'],dict) and 'apply' in node['op'] or kind=='boundary' and node['key']==root}
                ids=sorted({ident for key in keys if key in selected for ident in selected[key]})
                functions='\n'.join(all_bodies[ident] for ident in ids)
                slots=sorted(set(re.findall(r'@entry_k\d+',functions)))
                text='\n'.join(slot+' = global ptr null' for slot in slots)+'\n'+functions
                size=machine_size(base+'\n'+text,out/short/strategy/kind) if ids else sealed
                result[name][strategy][kind]=dict(total_nodes=len(keys),missing={key:skipped[key] for key in keys if key in skipped},
                    extra_bytes=size-sealed,extra_fragments=len(ids),extra_open_versions=sum(ident.startswith('open_') for ident in ids),
                    function_ratio=1+(size-sealed)/census['text_bytes'][name])
            print(short,strategy,len(skipped),'个节点无法单独切出',flush=True)
            (out/'results.json').write_text(json.dumps(result,indent=1,ensure_ascii=False))


if __name__=='__main__':
    main()
