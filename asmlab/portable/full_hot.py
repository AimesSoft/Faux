"""从完整轨迹按区域的自身指令数列出候选，不把指令份额当成耗时。"""
import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--manifest', type=Path)
parser.add_argument('traces', type=Path, nargs='+')
args = parser.parse_args()
routes = {} if args.manifest is None else {
    row['name']: row['route'] for row in json.loads(args.manifest.read_text(encoding='utf-8'))
}
for path in args.traces:
    counts = Counter()
    by_region = defaultdict(Counter)
    digest = hashlib.sha256()
    with path.open('rb') as trace:
        for line in trace:
            digest.update(line)
            _, _, _, region, _, operation = line.rstrip(b'\n').split(b'\t')
            name = region.decode()
            counts[name] += 1
            by_region[name][operation.decode()] += 1
    top = counts.most_common(20)
    result = dict(workload=path.stem, sha256=digest.hexdigest(), operations=counts.total(), top=top)
    if routes:
        result['coverage'] = [dict(
            region=name,
            host_only={op: count for op, count in sorted(by_region[name].items())
                       if op in routes and not (routes[op] == 'inline' or routes[op].startswith('verified_'))},
            needs_proof={op: count for op, count in sorted(by_region[name].items()) if routes.get(op, '').startswith('verified_')},
            unmapped={op: count for op, count in sorted(by_region[name].items()) if op not in routes},
        ) for name, _ in top]
    print(json.dumps(result, ensure_ascii=False))
