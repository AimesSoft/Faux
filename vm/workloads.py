"""生成私有执行形；循环和调用保留到字节码，不在生成器里执行。"""
import json
from contextlib import contextmanager
from pathlib import Path


def build(case):
    layouts = {'i32':'I32','bool':'Bool','Ints':{'Array':'i32'},'Point':{'Record':{'left':'i32','right':'i32'}},'Motion':{'Record':{'pos':'i32','speed':'i32'}},'Table':{'Map':'i32'}}
    resources = {'turn':['i32',0],'total':['i32',0],'cells':['Ints',[0]*64],'point':['Point',{'left':0,'right':1}],'motion':['Motion',{'pos':0,'speed':0}],'blank':['Table',{}]}
    resources.update(partial=['i32',0],pending=['bool',False]);lines=[json.dumps(dict(session=case,entry='tick',layouts=layouts,resources=resources,components={'Motion':'Motion'},installed=[],before_resume='tick' if case=='tasks' else None,budget=100000,fuel=100000))]
    def region(name,slots='',params='',owner=None,lower=None):
        nonlocal current,serial
        current=name;serial=0
        def ty(word):
            key,_,kind=word.partition(':');mode='Value';kind=kind or 'i32'
            if kind.startswith('&'):mode,kind='Inout',kind[1:]
            if kind.startswith('@'):mode,kind='Cursor',kind[1:]
            return key,{mode:kind}
        header=dict(signature=dict(params=[ty(word) for word in params.split()],result='i32'),slots=dict(ty(word) for word in slots.split()),owner=owner,lower=lower)
        lines.append('region '+name+' '+json.dumps(header))
    current='';marks={};serial=0
    def emit(op,*args):
        nonlocal serial
        site=f'{current}.{serial}:0';serial+=1
        if current.startswith('layer'):site=f'wrap_hot.{op}@patch:{owner_name(current)}/around:0/layer:{current[5:]}:0'
        failure='-' if op in ('Literal','Record','Int','Local','Copy','Less','Branch','Jump','Resource','Open','Row','Return','Yield') else '!'
        lines.append(f'{site} {failure} {op} '+json.dumps(args[0] if len(args)==1 else args))
    def mark(name):marks[name]=f'{current}.{serial}:0'
    @contextmanager
    def loop(index,bound):
        token=str(serial);head,body,end=('@'+tag+token for tag in ('head','body','end'))
        emit('Int',index,0);emit('Int','limit'+index,bound);mark(head);emit('Less','more',index,'limit'+index);emit('Branch','more',body,end);mark(body);yield
        emit('Add',index,index,'one');emit('Back',head);mark(end)
    def call(dst,name,**args):emit('Call',dst,name,args)
    def owner_name(name):return ('first','second','third')[int(name[5:])]
    region('seed','ptr:&i32 value one');emit('Resource','ptr','turn');emit('Read','value','ptr');emit('RemImm','value','value',17);emit('Int','one',1);emit('Add','value','value','one');emit('Return','value')
    region('finish','ptr:&i32 total turn one','value');emit('Resource','ptr','total');emit('Read','total','ptr');emit('Add','total','total','value');emit('RemImm','total','total',1000003);emit('Write','ptr','total');emit('Resource','ptr','turn');emit('Read','turn','ptr');emit('Int','one',1);emit('Add','turn','turn','one');emit('Write','ptr','turn');emit('Return','total')
    def mix(name):
        region(name,'three','value');emit('MulImm','value','value',17);emit('Int','three',3);emit('Add','value','value','three');emit('RemImm','value','value',1009);emit('Return','value')
    if case=='calls':
        mix('mix');region('pair','','value');call('value','mix',value='value');call('value','mix',value='value');emit('Return','value')
    if case.startswith('patch'):
        mix('hot');target='hot'
        for i in reversed(range(int(case[-1]))):
            name=f'layer{i}';region(name,'','value',owner_name(name),target);emit('Next','value',{'value':'value'});emit('Return','value');target=name
    if case=='tasks':
        region('worker','saved ptr:&i32 part','value last:bool');emit('MulImm','saved','value',3);emit('Resource','ptr','partial');emit('Read','part','ptr');emit('Add','part','part','value');emit('Write','ptr','part');lines.append('worker.pause:0 - Yield');emit('Read','part','ptr');emit('Add','part','part','saved');emit('Write','ptr','part');emit('Branch','last','@finish','@exit');mark('@finish');call('part','finish',value='part');mark('@exit');emit('Return','part')
    region('tick','one start sum a b temp i limiti pass limitpass more:bool pending:&bool last:bool trig:bool rr:&Point point:Point x:&i32 y:&i32 ra:&Ints cells:Ints rm:&Table table:Table row:&Motion dead:&Motion motion:Motion cursor:@Motion discarded:Motion initialrr:&Point initialra:&Ints initialrow:&Motion initialrm:&Table')
    if case=='tasks':
        emit('Resource','pending','pending');emit('Read','trig','pending');emit('Branch','trig','@toggle','@launch');mark('@launch');emit('Resource','x','partial');emit('Int','a',0);emit('Write','x','a')
    if case=='array':emit('Literal','cells','cells',{});emit('Local','ra','cells')
    if case=='map':emit('Resource','initialrm','blank');emit('Read','table','initialrm');emit('Local','rm','table')
    emit('Int','one',1);call('start','seed');emit('Int','sum',0)
    if case=='tasks':
        emit('Int','b',62)
        with loop('i',64):emit('Add','a','start','i');emit('Less','last','b','i');emit('Start','temp','worker',{'value':'a','last':'last'})
        emit('Less','trig','b','i');emit('Write','pending','trig');emit('Return','sum');mark('@toggle');emit('Int','a',0);emit('Less','trig','a','a');emit('Write','pending','trig');emit('Return','a')
    elif case=='math':
        emit('ToFix','a','sum');emit('Int','temp',3)
        with loop('i',512):emit('MulImm','start','start',17);emit('Add','start','start','temp');emit('RemImm','start','start',1009);emit('ToFix','b','start');emit('Quarter','b','b');emit('FixAdd','a','a','b')
        emit('FromFix','sum','a');emit('Add','sum','sum','start')
    elif case=='fields':
        emit('Record','point','point',{'left':'start','right':'one'});emit('Local','rr','point')
        with loop('i',512):
            emit('Field','x','rr','left');emit('Field','y','rr','left');emit('Read','a','y');emit('Field','y','rr','right');emit('Read','b','y');emit('Add','a','a','b');emit('RemImm','a','a',1009);emit('Write','x','a');emit('Field','y','rr','right');emit('Field','x','rr','left');emit('Read','a','x');emit('Add','b','a','i');emit('RemImm','b','b',1009);emit('Write','y','b')
        emit('Field','x','rr','left');emit('Field','y','rr','right');emit('Read','a','x');emit('Read','b','y');emit('Add','sum','a','b')
    elif case=='array':
        with loop('i',64):emit('Index','x','ra','i');emit('Add','a','i','start');emit('Write','x','a')
        with loop('pass',8):
            with loop('i',64):
                emit('Index','x','ra','i');emit('Index','y','ra','i');emit('Read','a','y');emit('MulImm','a','a',3);emit('Add','a','a','pass');emit('RemImm','a','a',1009);emit('Write','x','a');emit('Index','y','ra','i');emit('Read','a','y');emit('Add','sum','sum','a')
    elif case=='query':
        with loop('i',64):emit('Record','motion','motion',{'pos':'i','speed':'start'});emit('Spawn','Motion','motion')
        with loop('pass',8):
            emit('Open','cursor','Motion');mark('@rows');emit('Row','row','cursor','@endrows');emit('Field','x','row','pos');emit('Read','a','x');emit('Field','y','row','speed');emit('Read','b','y');emit('Add','a','a','b');emit('Write','x','a');emit('Field','x','row','pos');emit('Read','a','x');emit('Add','sum','sum','a');emit('Back','@rows');mark('@endrows')
        emit('Open','cursor','Motion');mark('@delete');emit('Row','dead','cursor','@done');emit('DestroyRow','discarded','dead');emit('Back','@delete');mark('@done')
    elif case=='map':
        emit('Int','b',1000)
        with loop('i',128):emit('MulImm','a','i',37);emit('Add','a','a','b');emit('Add','temp','start','i');emit('Put','rm','a','temp')
        with loop('i',512):emit('MulImm','a','i',13);emit('RemImm','a','a',128);emit('MulImm','a','a',37);emit('Add','a','a','b');emit('Key','x','rm','a');emit('Read','a','x');emit('Add','sum','sum','a')
    else:
        with loop('i',256 if case=='calls' else 512):call('start','pair' if case=='calls' else target,value='start')
        emit('Copy','sum','start')
    if case!='tasks':call('sum','finish',value='sum');emit('Return','sum')
    text='\n'.join(lines)+'\n'
    for key,site in marks.items():text=text.replace(json.dumps(key),json.dumps(site))
    return text

if __name__=='__main__':
    folder=Path(__file__).resolve().parent/'loads';folder.mkdir(exist_ok=True)
    for case in ('fields','array','query','math','calls','map','tasks','patch0','patch1','patch3'):(folder/(case+'.exec')).write_text(build(case))
