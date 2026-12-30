"""Build small, readable wire artifacts; expectations are not interpreter output."""
from pathlib import Path
import json

ROOT = Path(__file__).resolve().parent


def ident(name, pkg='base'):
    return dict(pkg=pkg, name=name)


def prim(name):
    return dict(prim=dict(name=name))


I, U = map(prim, ['i32', 'unit'])


def argument_type(slots):
    return dict(args=dict(slots=[dict(key=key, ty=ty, mode=mode) for key, ty, mode in slots]))


def op(tag, **kw):
    return {tag: kw} if kw else tag


class Tree:
    def __init__(self, pkg='base'):
        self.nodes = []
        self.pkg = pkg

    def n(self, code, ty, *kids, pos=False, tick=None, key=None):
        key = key or str(len(self.nodes)+1)
        self.nodes.append(dict(key=key, op=code, ty=ty, access='write' if pos else 'value',
                               edges=[dict(child=k['key'], use='forward' if k['access']=='write' else 'read') for k in kids],
                               site=dict(pkg=self.pkg, file='sample.fox', line=len(self.nodes)+1, column=1), tick=tick))
        return self.nodes[-1]

    def num(self, v): return self.n(op('lit', v=v), I)
    def unit(self): return self.n(op('lit', v=None), U)
    def pos(self): return self.n(op('resource', id=ident('out')), I, pos=True)
    def write(self, v): return self.n('store', U, self.pos(), v)
    def binary(self, name, a, b): return self.n(op('binary', name=name), I, a, b)
    def arg(self, k): return self.n(op('local', slot=k), I)
    def body(self, root): return dict(nodes=self.nodes, root=root['key'])

    def call(self, tag, name, args=(), slots=(), ty=I):
        plan=dict(target=ident(name), slots=slots)
        pack=self.n(op('arguments',plan=plan), argument_type((key,I,'val') for key,_ in slots),*args)
        return self.n(op(tag,plan=plan),ty,pack,tick='call' if tag=='apply' else 'start')


def api(result=U, params=()): return dict(params=[dict(key=k,ty=I) for k in params],result=result)


def decl(name, kind, **kw): return dict(id=ident(name),kind=kind,**kw)


def artifact(pkg='base', **kw): return dict(format=1,base='demo-1',pkg=pkg,domain='sim',**kw)


def patch(name, fn, key, sig, advice, body=None):
    return dict(id=ident(name,'mod'),target=dict(decl=ident(fn),key=key),api=sig,advice=advice,body=body)


def write(name, ds, mods, expected, registries=None, **script):
    root=ROOT/name
    root.mkdir(exist_ok=True)
    def canonical(x):
        if isinstance(x,list): return [canonical(v) for v in x]
        if not isinstance(x,dict): return x
        if set(x) == {'args'}: return x
        defaults={}
        if 'format' in x: defaults=dict(imports=[],decls=[],extensions=[],patches=[])
        elif 'kind' in x and 'id' in x: defaults=dict(generics=[],api=api(),members=[],initial=None,body=None,effects=dict(read=False),stage=None,after=[],nosuspend=False)
        elif 'uses' in x or 'allowed' in x: defaults=dict(anchor=None,api=api(),members=[],uses=[])
        elif 'advice' in x: defaults=dict(after=[])
        elif 'result' in x: defaults=dict(captures=[])
        elif 'ty' in x and 'key' in x and 'op' not in x: defaults=dict(mode='val',defaultRoot=None)
        elif 'ty' in x and 'name' in x: defaults=dict(initial=None,fallback=None)
        elif 'slots' in x: defaults=dict(types=[],receiver=False)
        elif 'frames' in x: defaults=dict(inputs=[],fuel=5000000,budget=10000000,depth=1024)
        elif 'read' in x or not x: defaults=dict(read=False,write=False,suspend=False)
        return {k:canonical(v) for k,v in (defaults|x).items()}
    def save(filename,value): (root/filename).write_text(json.dumps(value if filename=='expected.json' else canonical(value),ensure_ascii=False,indent=2)+'\n')
    save('base.json',artifact(decls=[decl('out','resource',api=api(I),initial={'value':0}),*ds]))
    if mods:
        imports=[]
        for p in mods.get('patches',[]):
            target=p['target']; d=next(d for d in ds if d['id']==target['decl'])
            imports.append(dict(target=d['id'],kind=d['kind'],anchor=target['key'],api=p['api'],uses=[{'wrap':{'downstreamCounts':[0,1,2]}}],domain='sim',allowed=dict(read=True,write=True,suspend=True)))
        for ext in mods.get('extensions',[]):
            imports.append(dict(target=ext['target'],kind='variant',domain='sim',allowed={}))
        save('mod.json',artifact('mod',imports=imports,**mods))
    save('script.json',dict(frames=len(expected),**script))
    save('expected.json', [dict(frame=frame,resources=dict(out=value),tasks=tasks,fault=fault,events=[],entities=[],registries=registries or {},overlay=[],viewErrors=[],output=[],log=[],mods=['mod'] if mods else []) for frame,value,tasks,fault in expected])


def fixtures():
    t=Tree(); out=t.write(t.binary('add',t.n('load',I,t.pos()),t.num(1)))
    write('system',[decl('tick','system',body=t.body(out))],None,[(1,1,0,None),(2,2,0,None)])
    f=Tree(); fun=decl('id','function',api=api(I,['x']),body=f.body(f.arg('x')))
    t=Tree(); call=t.call('apply','id',[t.num(3)],[['x',op('arg',index=0)]])
    sys=decl('tick','system',body=t.body(t.write(call)))
    p=Tree('mod'); a=p.n(op('next',replace=['x']),I,p.binary('add',p.arg('x'),p.num(1)),tick='next'); b=p.n(op('next',replace=[]),I,tick='next')
    ret=p.n('ret',I,p.binary('add',a,b)); body=p.body(p.n('block',I,ret,p.num(90)))
    write('around',[fun,sys],dict(patches=[patch('twice','id','$entry',fun['api'],'around',body)]),[(1,7,0,None)])
    t=Tree(); value=t.num(4); sys=decl('tick','system',body=t.body(t.write(value)))
    write('commute',[sys],dict(patches=[patch(tag,'tick',value['key'],api(I),op(tag,n=num)) for tag,num in [('scale',3),('add',2),('atMost',16)]]),[(1,16,0,None)])
    t=Tree(); a=t.num(7); task=decl('worker','task',body=t.body(t.write(a)))
    t=Tree(); sys=decl('tick','system',body=t.body(t.call('start','worker',ty=U)))
    p=Tree('mod'); body=p.body(p.n('block',I,p.n('yield',U),p.n(op('next',replace=[]),I,tick='next')))
    write('yield',[task,sys],dict(patches=[patch('sleep','worker',a['key'],api(I),'around',body)]),[(1,0,1,None),(2,7,1,None)])
    t=Tree(); first=t.write(t.num(8)); bad=t.binary('div',t.num(1),t.num(0)); fault=dict(message='divide-zero',kind='DivideZero',segment=0,semanticSite=dict(decl=ident('tick'),key=bad['key'],path=[],operation=0),module='base',file='sample.fox',line=bad['site']['line'],col=1,function='tick',frame=0,isMod=False)
    sys=decl('tick','system',body=t.body(t.n('block',U,first,t.write(bad))))
    write('rollback',[sys],None,[(0,0,0,fault)])
    t=Tree(); en=decl('Color','variant',members=[dict(name='Red',ty=U)])
    def color(tag): return t.n(op('construct',form='variant',names=[tag]),dict(named=dict(id=en['id'])))
    def pat(tag): return op('tag',name=tag,payload=[])
    def choose(subject): return t.n(op('matchOn',patterns=[pat('Red')]),I,subject,t.num(2),t.n('miss',I))
    left=color('Red'); a=choose(left); right=color('Red'); b=choose(right); sys=decl('tick','system',body=t.body(t.write(t.binary('add',a,b))))
    p=Tree('mod'); body=p.body(p.num(5))
    patches=[patch('blue','tick',a['key'],api(I),op('extraCase',pattern=pat('Blue')),body)]
    for tag,subject in [('Blue',left),('Green',right)]:
        p=Tree('mod'); body=p.body(p.n(op('construct',form='variant',names=[tag]),subject['ty']))
        patches.append(patch('make'+tag,'tick',subject['key'],api(subject['ty']),'replace',body))
    write('variant',[en,sys],dict(extensions=[dict(target=en['id'],members=[dict(name=k,ty=U,fallback='Red') for k in ['Blue','Green']])],patches=patches),[(1,7,0,None)])
    f=Tree(); sig=api(I,['x','y']); sig['params'][1]['defaultRoot']=f.arg('x')['key']
    fun=decl('pair','function',api=sig,body=f.body(f.binary('add',f.arg('x'),f.arg('y'))))
    t=Tree(); invocation=t.call('apply','pair',[t.num(3)],[['x',op('arg',index=0)],['y','defaultValue']]); sys=decl('tick','system',body=t.body(t.write(invocation)))
    p=Tree('mod'); body=p.body(p.n(op('next',replace=['x']),I,p.num(4),tick='next'))
    write('default',[fun,sys],dict(patches=[patch('change','pair','$entry',sig,'around',body)]),[(1,7,0,None)])
    reg=decl('items','registry',api=api(I)); stage=decl('catalog','stage'); g=Tree(); lit=g.num(2)
    gen=decl('produce','generator',stage=stage['id'],body=g.body(g.n(op('register',registry=reg['id'],key='first'),U,lit)))
    g=Tree(); read=g.n(op('registryGet',id=reg['id']),I,g.n(op('lit',v='first'),prim('text')))
    other=decl('copy','generator',after=[gen['id']],stage=stage['id'],body=g.body(g.n(op('register',registry=reg['id'],key='second'),U,read)))
    t=Tree(); sys=decl('tick','system',body=t.body(t.write(t.n(op('registryGet',id=reg['id']),I,t.n(op('lit',v='second'),prim('text'))))))
    write('stage',[stage,reg,other,gen,sys],dict(patches=[patch('boost','produce',lit['key'],api(I),op('scale',n=3))]),[(1,6,0,None)],registries={'items':{'first':6,'second':6}})
    f=Tree(); fun=decl('f','function',api=api(I),body=f.body(f.num(3)))
    t=Tree(); result=t.call('apply','f'); out_ty=dict(named=dict(id=ident('out')))
    addr=t.n(op('resource',id=ident('out')),out_ty,pos=True); field=t.n(op('field',name='n'),I,addr,pos=True)
    sys=decl('s','system',body=t.body(t.n('store',U,field,result)))
    write('adjust-ab',[fun,sys],None,[(1,{'n':11},0,None)])
    folder=ROOT/'adjust-ab'
    def load(file): return json.loads((folder/file).read_text())
    def save(file,x): (folder/file).write_text(json.dumps(x,indent=2)+'\n')
    base=load('base.json'); resource=base['decls'][0]; resource.update(initial={'value':{'n':0}},members=[dict(name='n',ty=I,initial=None,fallback=None)]); resource['api']['result']=out_ty; save('base.json',base)
    expected=load('expected.json'); expected[0]['mods']=['a','b']; save('expected.json',expected)
    import copy
    template=json.loads((ROOT/'commute/mod.json').read_text())
    for pkg,adjustments in [('a',[('scale',2),('atLeast',4)]),('b',[('add',3),('atMost',11)])]:
        mod=copy.deepcopy(template); mod['pkg']=pkg; mod['imports']=mod['imports'][:1]; mod['imports'][0].update(target=fun['id'],kind='function',anchor='$entry')
        mod['patches']=mod['patches'][:2]
        for item,(tag,n) in zip(mod['patches'],adjustments): item.update(id=ident(tag,pkg),target=dict(decl=fun['id'],key='$entry'),advice=op(tag,n=n))
        save('mod_'+pkg+'.json',mod)


if __name__=='__main__': fixtures()
