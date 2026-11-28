import argparse
from collections import Counter
import json
import re
import xml.etree.ElementTree as ET


def category(stack):
    for name in stack:
        if '::barrier' in name or re.search(r'::(?:begin|finish)$', name):
            return '事务与写屏障'
        if 'serde_json' in name or '::Codec::' in name or re.search(r'Context::(?:place|raw|value|key|index)$', name):
            return 'ABI值与位置转换'
        if 'faux_runtime' in name:
            return '运行时'
        if '::interpret' in name:
            return '解释段自身及辅助函数'
        if name == 'n6_world' or 'Context::dispatch' in name:
            return 'ABI分派及未单独符号化的转换'
        if re.fullmatch(r'region(?:\d+|_entry)', name):
            return '原生区域'
    return '调度及其他'


def summarize(path, frames):
    names, stacks, weights = {}, {}, {}
    own, inclusive, groups = Counter(), Counter(), Counter()
    samples = 0
    for row in ET.parse(path).iter('row'):
        trace = row.find('tagged-backtrace')
        if trace is None:
            continue
        weight = row.find('weight')
        if 'id' in weight.attrib:
            weights[weight.get('id')] = int(weight.text)
        duration = weights[weight.get('ref') or weight.get('id')]
        if 'id' in trace.attrib:
            stack = []
            for frame in trace.iter('frame'):
                if 'id' in frame.attrib:
                    names[frame.get('id')] = re.sub(r'::h[0-9a-f]{16}$', '', frame.get('name', '?'))
                stack.append(names[frame.get('ref') or frame.get('id')])
            stacks[trace.get('id')] = stack
        stack = stacks[trace.get('ref') or trace.get('id')]
        if not stack:
            continue
        samples += 1
        own[stack[0]] += duration
        for name in set(stack):
            inclusive[name] += duration
        groups[category(stack)] += duration
    def per_frame(duration):
        return round(duration / frames / 1e6, 4)
    def entry(name):
        return dict(symbol=name, self_ms=per_frame(own[name]), inclusive_ms=per_frame(inclusive[name]))
    return dict(frames=frames, samples=samples, sampled_ms_per_frame=per_frame(own.total()),
                groups_ms={key: per_frame(value) for key, value in groups.most_common()},
                top20_by_self=[entry(name) for name, _ in own.most_common(20)],
                runtime_by_inclusive=[entry(name) for name, _ in inclusive.most_common() if 'faux_runtime' in name],
                swim_inclusive_ms=(per_frame(sum(value for name,value in inclusive.items() if name.endswith('::interpret')))
                                   if any(name.endswith('::interpret') for name in inclusive) else None))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description='按采样权重汇总完整游戏的原生剖面')
    parser.add_argument('xml')
    parser.add_argument('frames', type=int)
    args = parser.parse_args()
    print(json.dumps(summarize(args.xml, args.frames), indent=2, ensure_ascii=False))
