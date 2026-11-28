"""测量常驻、上传、回读和端到端；每次都等待队列完成。"""
import json
from pathlib import Path
from time import perf_counter_ns

import numpy as np
import wgpu

adapter = wgpu.gpu.request_adapter_sync(power_preference='high-performance')
device = adapter.request_device_sync()
queue = device.queue
pipeline = device.create_compute_pipeline(layout='auto', compute=dict(
    module=device.create_shader_module(code=Path(__file__).with_name('mend.wgsl').read_text()), entry_point='main'))
print(json.dumps(dict(adapter=dict(adapter.info), wgpu=wgpu.__version__)), flush=True)
for count in [1,100,1000,10000,100000,1000000]:
    indices = np.arange(count, dtype=np.int32)
    values, limits = indices%113-50, indices%73-25
    flags = wgpu.BufferUsage
    inputs = [device.create_buffer_with_data(data=data, usage=flags.STORAGE|flags.COPY_DST) for data in (values,limits)]
    output = device.create_buffer(size=count*8,usage=flags.STORAGE|flags.COPY_SRC)
    group = device.create_bind_group(layout=pipeline.get_bind_group_layout(0), entries=[
        dict(binding=index, resource=dict(buffer=buffer)) for index, buffer in enumerate([*inputs,output])])
    def upload():
        for buffer,data in zip(inputs,(values,limits)): queue.write_buffer(buffer,0,data)
    def dispatch():
        encoder=device.create_command_encoder(); compute=encoder.begin_compute_pass()
        compute.set_pipeline(pipeline); compute.set_bind_group(0,group); compute.dispatch_workgroups((count+63)//64)
        compute.end(); queue.submit([encoder.finish()])
    def download(): return queue.read_buffer(output)
    def full(): upload(); dispatch(); return download()
    expected=np.column_stack((np.minimum(values+1,limits),np.zeros_like(values)))
    def check(data): np.testing.assert_array_equal(np.frombuffer(data,dtype=np.int32).reshape(-1,2),expected)
    check(full()); times={}
    for operation in (upload,dispatch,download,full):
        samples=[]
        for trial in range(12):
            start=perf_counter_ns(); result=operation(); queue.on_submitted_work_done_sync(); elapsed=perf_counter_ns()-start
            if trial: samples.append(elapsed)
            if result is not None: check(result)
        times[operation.__name__]=samples
    print(json.dumps(dict(rows=count,ns=times)),flush=True)
