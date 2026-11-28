"""从同一轮逐例报告汇总三层指标；不把未执行的程序或缺帧计为相同。"""
import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path


def read_cases(path):
    cases = {}
    with path.open() as stream:
        for line in stream:
            row = json.loads(line)
            key = row['group'], row['case']
            if key in cases:
                raise ValueError(f'用例重复：{key}')
            cases[key] = row
    return cases


def summarize(source, layers):
    checks, runs = read_cases(source), read_cases(layers)
    if runs.keys() != checks.keys():
        raise ValueError('两份清单的用例不同')
    corpus, remaining, fields = defaultdict(Counter), defaultdict(list), defaultdict(Counter)
    artifacts, suites, behavior, frames, other, first = (Counter() for _ in range(6))
    faults = strict_reject = accepted = 0
    for (group, label), check in checks.items():
        status = check['status']
        corpus[group][status] += 1
        remaining[group]
        if status == 'accept':
            accepted += 1
        elif check.get('allDiagnosticsCovered'):
            strict_reject += 1
        else:
            remaining[group].append(label)
        if status != 'accept':
            continue
        run = runs[group, label]
        suites[run['artifactStatus']] += 1
        for item in run['artifacts']:
            artifacts[item['status']] += 1
            if item['status'] == 'different':
                for field, counts in item['fields'].items():
                    fields[field].update(counts)
        track = run['behavior']['lean']
        behavior[track['status']] += 1
        mismatch = None
        for row in track.get('frames', []):
            (frames if row['kind'] == 'frame' else other)[row['status']] += 1
            faults += row.get('faults', 0)
            if mismatch is None and row['status'] != 'equal':
                mismatch = str(row['examples'][0][0]) if row.get('examples') else row['status']
        if track['status'] == 'different':
            first[mismatch or track['reason']] += 1

    def column(status):
        return {field: counts[status] for field, counts in sorted(fields.items()) if counts[status]}

    return dict(seeds=sum(corpus['generated'].values()), programs=len(checks), sourceReport=str(source),
                layersReport=str(layers), strictMatches=accepted + strict_reject, jointlyAccepted=accepted,
                rejectWithAllDiagnosticsCovered=strict_reject,
                rejectWithOnlySomeDiagnosticsCovered=sum(check.get('allDiagnosticsCovered') is False for check in checks.values()),
                byCorpus=corpus, remaining=remaining, artifactComparisons=artifacts['equal'] + artifacts['different'],
                identicalArtifacts=artifacts['equal'], pairedArtifactFieldDifferences=column('different'),
                pairedFieldsAbsentInLean=column('missingLean'), pairedFieldsAbsentInRust=column('missingRust'),
                missingArtifactFiles={key: count for key, count in artifacts.items() if key.startswith('missing')},
                completeArtifactPrograms=suites['equal'] + suites['different'], identicalArtifactPrograms=suites['equal'],
                frameComparisons=frames['different'] + frames['equal'], identicalFrames=frames['equal'],
                missingFrames=frames['missing'], identicalReplayPrograms=behavior['equal'],
                unreplayedPrograms=behavior['skipped'], replayPrograms=behavior, pairedFaultRecords=faults,
                otherSnapshots=other, firstReplayDifference=first)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('layers', type=Path)
    args = parser.parse_args()
    print(json.dumps(summarize(args.source.resolve(), args.layers.resolve()), ensure_ascii=False, indent=2))
