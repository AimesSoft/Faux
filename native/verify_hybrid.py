import argparse
import json
import subprocess
from statistics import median

from demo_verify import compare_shared, stream_sources
from program_verify import TARGET, OUTPUT, modules


def main():
    parser = argparse.ArgumentParser(description='含任务的封闭流处理程序对照；先运行 demo_verify.py --emit-only --static')
    parser.add_argument('stage', choices=['long', 'bench', 'timing', 'report'])
    args = parser.parse_args()
    target = TARGET
    image = OUTPUT / 'demo-with-tasks'
    bench = image / 'hybrid-bench'
    bench.mkdir(exist_ok=True)
    sources = stream_sources()

    def compare(out, frames, warmup):
        out.mkdir(parents=True, exist_ok=True)
        script = out / 'input.json'
        script.write_text(json.dumps(dict(frames=frames, call='stream.session.setup')))
        result = compare_shared(target / 'program', image, script, out, modules(sources), warmup)
        (out / 'result.json').write_text(json.dumps(result) + '\n')

    if args.stage == 'long':
        compare(image / 'hybrid', 2000, 0)
    elif args.stage == 'bench':
        for index in range(1, 6):
            compare(bench / str(index), 120, 20)
        raw = subprocess.check_output([target / 'examples/reference_time', *sources], text=True)
        (bench / 'reference.json').write_text(raw)
    else:
        rounds = [json.loads((bench / str(index) / 'result.json').read_text()) for index in range(1, 6)]
        if any((row['timed_frames'], row['attempts'] - row['timed_frames'], row['committed'], row['fault']) != (100, 20, 120, None) for row in rounds):
            raise ValueError('计时窗口或完成帧数不符')
        reference = json.loads((bench / 'reference.json').read_text())
        timings = {kind: [row[key] / row['timed_frames'] / 1e6 for row in rounds]
                   for kind, key in [('native', 'native_frame_ns'), ('exec', 'oracle_frame_ns')]}
        timings['compiler'] = [elapsed / reference['timed'] / 1e6 for elapsed in reference['reference_ns']]
        summary = dict(rounds_ms=timings, median_ms={key: median(values) for key, values in timings.items()})
        if args.stage == 'timing':
            print(json.dumps(summary, indent=2))
            return
        long = json.loads((image / 'hybrid/result.json').read_text())
        if long['committed'] != 2000 or long['attempts'] != 2000 or long['fault'] is not None:
            raise ValueError('没有流处理程序逐帧通过的结果')
        static = json.loads((image / 'static/result.json').read_text())
        if static['machine_equal'] != static['regions'] + 1 or static['ir_equal'] != static['machine_equal']:
            raise ValueError('未核对全部原生区域与静态入口')
        print(json.dumps(dict(comparison=long, static=static, **summary), indent=2))


if __name__ == '__main__':
    main()
