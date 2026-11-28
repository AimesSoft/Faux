"""核验分片、语料交集与逐对计数；不把诊断复跑或定向探针加入分母。"""
from collections import Counter
import json
from pathlib import Path
import sys


def rows(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


def main():
    result, arm, x86 = map(Path, sys.argv[1:])
    shards = sorted([dict(row, machine='arm64') for path in arm.glob('*.jsonl') for row in rows(path)]
                    + [dict(row, machine='x86_64') for row in rows(x86)], key=lambda row:row['start'])
    cursor = 0
    machines = Counter()
    for row in shards:
        assert row['start'] == cursor
        cursor = row['end']
        counts = Counter(f'{seed%12}:一致' for seed in range(row['start'], cursor))
        assert counts == row['counts']
        machines[row['machine']] += counts.total()
    assert cursor == 200001
    reference = {row['case']:row for row in rows(result/'complete-runtime.jsonl')}
    mutations = {row['case']:row for row in rows(result/'mutation-backends.jsonl')}
    assert len(reference) == 288 and mutations.keys() == reference.keys()
    executed = 0
    lean_errors = 0
    for key, row in mutations.items():
        ref = reference[key]
        if row.get('source') == '拒绝':
            assert ref['管线'][0] == ref['Lean'][0] == '前端拒绝'
            continue
        assert ref['管线'][0] == '一致' and ref['Lean'][0] in ('一致','不一致')
        assert row['vm'] == row['native'] and row['vm']['snapshots'] > 0
        executed += 1
        lean_errors += ref['Lean'][0] == '不一致'
    typed = Counter()
    for row in rows(result/'four-engine.jsonl'):
        if 'counts' in row: typed.update(row['counts'])
    assert typed.total() == cursor and all(key.endswith(':equal') or key.endswith(':equal|lean:"patch interface addon::inside"') for key in typed)
    total = cursor + executed
    lean_errors += sum(count for key,count in typed.items() if not key.endswith(':equal'))
    (result/'native-shards.jsonl').write_text(''.join(json.dumps(row,ensure_ascii=False)+'\n' for row in shards))
    summary = json.loads((result/'summary.json').read_text())
    for key, record in summary['pairs'].items():
        different = lean_errors if 'lean' in key.split(':') else 0
        record.update(completed=total, equal=total-different, different=different)
        if key not in ('reference:pipeline','reference:lean','pipeline:lean'):
            record['method'] = '直接，共同状态' if 'pipeline' in key.split(':') else '通过安全机，共同状态及装载'
    summary.update(native_mixed=sum(row['mixed'] for row in shards), native_machines=machines,
                   native_codegen='类型程序：LLVM 21 MCJIT；209 份变异：clang -O3；原先 1000 例 AOT 重叠切片不另计。',
                   five_way=dict(attempted=total, equal=total-lean_errors, different=lean_errors),
                   runner_incident='x86-runner-incident.txt')
    (result/'summary.json').write_text(json.dumps(summary,ensure_ascii=False,indent=2)+'\n')


if __name__ == '__main__': main()
