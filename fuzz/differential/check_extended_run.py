"""从已完成分片重算本轮对数。装载前挡住的程序不能算作 VM 或原生执行。"""
import argparse
from collections import Counter
from itertools import combinations
import json
from pathlib import Path


def summarize(directory, historical_x86=False):
    def rows(name):
        return [json.loads(line) for line in (directory/name).read_text().splitlines()]

    def partition(records, start, end):
        for record in sorted(records, key=lambda item:item['start']):
            assert record['start'] == start and sum(record['counts'].values()) == record['end']-start
            start = record['end']
        assert start == end

    typed = [row for row in rows('four-engine.jsonl') if 'counts' in row]
    start, end = min(row['start'] for row in typed), max(row['end'] for row in typed)
    partition(typed, start, end)
    typed_files = ['x86-typed' if historical_x86 else 'arm64-replay-typed', 'arm64-typed']
    native = [row for name in typed_files for row in rows(name+'.jsonl')]
    partition(native, start, end)
    for row in native:
        assert Counter(f'{seed%12}:一致' for seed in range(row['start'],row['end'])) == row['counts']
    for row in typed:
        families = Counter()
        for key, number in row['counts'].items():
            family, outcome = key.split(':', 1)
            assert outcome in ('equal','equal|lean:false/false','equal|lean:"patch interface addon::inside"')
            families[int(family)] += number
        assert families == Counter(seed%12 for seed in range(row['start'],row['end']))

    extended = rows('extended.jsonl')
    first = extended[0]['seed']
    assert [row['seed'] for row in extended] == list(range(first, first+len(extended)))
    extended_files = (sorted(directory.glob('x86-extended*.jsonl')) if historical_x86 else
                      [directory/'arm64-replay-extended.jsonl'])
    shards = [row for path in extended_files for row in rows(path.name) if 'counts' in row]
    partition(shards, first, first+len(extended))
    for shard in shards:
        expected = Counter((row['seed']%12,row['status']) for row in extended[shard['start']-first:shard['end']-first])
        observed = Counter()
        for key, value in shard['counts'].items():
            family, outcome = key.split(':',1)
            if outcome == '一致': status = 'equal'
            elif outcome == '数值字面量超出布局': status = 'load:"数值字面量超出布局"'
            else:
                assert outcome.endswith('移位的两边都应当是整数')
                status = 'reject'
            observed[int(family),status] += value
        assert expected == observed
    assert all(row.get('vm_pipeline',True) and row.get('order_ok',True) for row in extended)

    if first:
        assert all(row['query_ok'] for row in extended if row['family']=='query')
    mutations = {}; backends = {}
    if (directory/'mutation-runtime.jsonl').exists():
        mutations = {row['case']:row for row in rows('mutation-runtime.jsonl')}
        backends = {row['case']:row for row in rows('mutation-backends.jsonl')}
        if historical_x86:
            assert backends == {row['case']:row for row in rows('x86-mutation-backends.jsonl')}
        assert mutations.keys() == backends.keys()
    mutation_runs = 0
    for case, row in mutations.items():
        other = backends[case]
        if 'source' in other:
            assert row['管线'][0] == row['Lean'][0] == '前端拒绝'
        else:
            assert row['管线'][0] == row['Lean'][0] == '一致'
            assert other['vm'] == other['native'] and other['vm']['snapshots'] > 0
            mutation_runs += 1

    front = Counter()
    front_batches = [row for row in rows('frontend.jsonl') if 'counts' in row]
    partition([row for row in front_batches if row['start']>=start], start, end)
    partition([row for row in front_batches if row['start']<start], first, first+len(extended))
    for row in front_batches:
        for key,count in row['counts'].items():
            rust,lean = key.split(':'); front[f'{0 if rust=="true" else 1}:{lean}'] += count
    for name in ('sampler-front.jsonl','conformance-front.jsonl'):
        if (directory/name).exists():
            front.update(':'.join(map(str,row['codes'])) for row in rows(name))

    pairs = {}
    for left,right in combinations(('reference','pipeline','vm','native','lean'),2):
        count = end-start+mutation_runs
        different = sum(value for row in typed for key,value in row['counts'].items() if '|lean:' in key) if right=='lean' else 0
        for row in extended:
            if row['status']=='reject': continue
            if row['status'].startswith('load:') and {left,right} & {'vm','native'}: continue
            count += 1
            if right=='lean':
                equal = row['reference_lean'] if left=='reference' else row.get('pipeline_lean',False)
            else:
                equal = row['status']=='equal'
            different += not equal
        pairs[f'{left}:{right}'] = dict(completed=count,equal=count-different,different=different)
    if first:
        return dict(revision=directory.name,typed_range=[start,end],extended_range=[first,first+len(extended)],
                    generated=end-start+len(extended),extended_status=Counter(row['status'] for row in extended),
                    pairs=pairs,frontend=front,five_way=pairs['vm:lean'],confirmed=['001','003','006','007'],new=[],
                    native_ranges={name:[[row['start'],row['end']] for row in rows(name+'.jsonl')]
                                   for name in typed_files},native_extended_files=[path.name for path in extended_files],
                    native_mixed=sum(row['mixed'] for row in native+shards),
                    scope='参考、安全及 Lean 核对完整快照；VM、原生逐帧对安全机的共同可观测状态与故障四元组，其他配对经安全机。Lean 装载拒绝计分歧；共同降级失败不计 VM 或原生执行。')
    return dict(revision=directory.name,typed=200000,typed_range=[200400,400400],extended=len(extended),mutations=len(mutations),
                mutation_runs=mutation_runs,sampler_front=256,pairs=pairs,frontend=front,
                confirmed=['001','003','006','007'],new=['006','007'],not_reproduced=['002'],unsupported=['004','005'],
                native_sources={'x86_clang_21_O2':{'typed':[200400,201650],'extended':[0,882]},
                                'arm64_llvm_21_mcjit':{'typed':[201650,400400]},'arm64_and_x86_clang_O3':{'mutations':mutation_runs}},
                five_way=pairs['vm:lean'],native_mixed_typed=sum(row['mixed'] for row in native+shards),
                scope='参考、安全与 Lean 对照完整快照和故障四元组；VM 与原生直接对安全机的共同状态及故障，其他对经安全机投影。Lean 装载拒绝计分歧；公共降级失败不计作 VM 或原生已执行。')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('directory', type=Path)
    parser.add_argument('--historical-x86', action='store_true', help='仅复算硬件故障通告前的历史统计')
    args = parser.parse_args()
    print(json.dumps(summarize(args.directory, args.historical_x86), ensure_ascii=False, indent=2))
