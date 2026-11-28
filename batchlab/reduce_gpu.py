import json
import numpy as np
from time import perf_counter_ns
import wgpu

adapter=wgpu.gpu.request_adapter_sync(power_preference='high-performance');device=adapter.request_device_sync();queue=device.queue
print(json.dumps(dict(device=adapter.info['device'],backend=adapter.info['backend_type'])),flush=True)
for name,expr in [('motes','1u'),('calm','u32(data[row+1u]!=0)'),('shelter','shelter(row,count)')]:
    shader='''@group(0) @binding(0) var<storage,read> data:array<i32>;
@group(0) @binding(1) var<storage,read_write> result:atomic<u32>;
var<workgroup> shared_sum:array<u32,64>;
fn shelter(row:u32,count:u32)->u32 {
 let kind=data[row+1];let dx=data[row+1+count]-16;let dy=data[row+1+2*count]-16;
 let distance=select(dx,-dx,dx<0)+select(dy,-dy,dy<0);
 let radius=array<i32,5>(-1,-1,-1,3,-1);let power=array<u32,5>(6,1,1,2,9);
 return select(0u,power[kind],distance<=radius[kind]);}
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let row=id.x;let count=u32(data[0]);var value=0u;if row<count {value=EXPR;}
 shared_sum[lane]=value;workgroupBarrier();for(var stride=32u;stride>0u;stride/=2u){if lane<stride {shared_sum[lane]+=shared_sum[lane+stride];}workgroupBarrier();}
 if lane==0u {atomicAdd(&result,shared_sum[0]);}}'''.replace('EXPR',expr)
    pipeline=device.create_compute_pipeline(layout='auto',compute=dict(module=device.create_shader_module(code=shader),entry_point='main'))
    for count in [1,100,1000,10000,100000,1000000]:
        rows=np.arange(count,dtype='<i4');kind=rows%5;xx=12+rows%9;yy=13+rows%7
        columns={'motes':[],'calm':[rows%3],'shelter':[kind,xx,yy]}[name];data=np.concatenate((np.array([count],dtype='<i4'),*columns))
        expected={'motes':count,'calm':np.count_nonzero(rows%3),'shelter':2*np.count_nonzero((kind==3)&((abs(xx-16)+abs(yy-16))<=3))}[name]
        flags=wgpu.BufferUsage;inputs=device.create_buffer_with_data(data=data,usage=flags.STORAGE|flags.COPY_DST);output=device.create_buffer(size=4,usage=flags.STORAGE|flags.COPY_DST|flags.COPY_SRC)
        group=device.create_bind_group(layout=pipeline.get_bind_group_layout(0),entries=[dict(binding=index,resource=dict(buffer=buffer)) for index,buffer in enumerate((inputs,output))]);samples={}
        def submit():
            encoder=device.create_command_encoder();encoder.clear_buffer(output);stage=encoder.begin_compute_pass();stage.set_pipeline(pipeline);stage.set_bind_group(0,group);stage.dispatch_workgroups((count+63)//64);stage.end();queue.submit([encoder.finish()])
        for mode in ['dispatch','upload','download','full']:
            series=[]
            for trial in range(12):
                start=perf_counter_ns()
                if mode in ('upload','full'):queue.write_buffer(inputs,0,data)
                if mode in ('dispatch','full'):submit()
                if mode in ('download','full'):result=queue.read_buffer(output)
                queue.on_submitted_work_done_sync();elapsed=perf_counter_ns()-start
                if mode in ('download','full'):assert int.from_bytes(result,'little')==expected,'归约总和不一致'
                if trial:series.append(elapsed)
            samples[mode]=series
        print(json.dumps(dict(query=name,rows=count,sum=int(expected),ns=samples)),flush=True)
