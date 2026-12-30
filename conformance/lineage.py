"""跨版本制品的端到端回归。"""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


class Lineage(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix='faux-lineage-', dir='/tmp')
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name)

    def source(self, name, text):
        path = self.directory / name
        path.write_text(text)
        return path

    def command(self, command, *args, error=None):
        proc = subprocess.run([command, *args], cwd=ROOT, text=True, capture_output=True, timeout=60)
        if error is not None:
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn(error, proc.stderr)
        else:
            self.assertEqual(proc.returncode, 0, proc.stderr)
        return proc

    def emit(self, name, version, sources, *flags, error=None):
        folder = self.directory / name
        self.command(self.compiler, 'emit', *sources, *flags, '--base', version, '-o', folder, error=error)
        return folder

    def publish(self, raw, old, output, version, *flags, error=None):
        proc = self.command(self.compiler, 'api', raw, '--prior', old, '--base', version, *flags, error=error)
        if error is None:
            output.write_text(proc.stdout)
            return json.loads(proc.stdout)

    def test_migration_and_isolation(self):
        old = self.source('old.fox', '''module t : sim
use std.game.*
phase p
struct OutState { n: i32 }
var out: OutState = default
enum Mood { Idle, Score(i32) }
fn make() -> Mood { Mood.Score(1) }
fn score(x: i32) -> i32 { x }
fn gone() -> i32 { 1 }
''')
        good = self.source('good.fox', '''module good : sim
use std.game.*
use t.*
patch wrap on score {
    around(x) -> i32 { next(x: x + 1) }
}
system run in p {
    out.n = score(3) + match make() { Mood.Idle => 0, Mood.Score(value) => value }
}
''')
        bad = self.source('bad.fox', '''module bad : sim
use std.game.*
use t.*
system dead in p { out.n = gone() }
''')
        new = self.source('new.fox', '''module t : sim
use std.game.*
phase p
struct OutState { value was n: i32 }
var out: OutState = default
enum Mood { Idle, Score(i32), New(n: i32) else Mood.Score(n + 1) }
fn make() -> Mood { Mood.New(7) }
was score fn points(x: i32, y: i32 = x) -> i32 { x + y }
''')
        old_art = self.emit('old', '1', [old], '--mod', good, '--mod', bad)
        new_art = self.emit('new', '2', [new], '--prior', old_art)
        for module in ('good', 'bad'):
            (new_art / f'{module}.json').write_bytes((old_art / f'{module}.json').read_bytes())
        reports = json.loads(self.command(self.compiler, 'compat', old_art / 't.json', new_art / 't.json',
                                          new_art / 'bad.json', new_art / 'good.json').stdout)
        self.assertIn('删除', reports[0]['shape'][0]['message'])
        self.assertEqual(reports[1]['composition'], {'Ok': None})
        self.assertEqual(len(reports[1]['behavior']), 1)
        script = self.source('script.json', '{"frames":1}')
        proc = self.command(self.pipeline, new_art, script, 't', 'bad', 'good')
        self.assertIn('模组 bad 未装载', proc.stderr)
        snapshot = json.loads(proc.stdout.splitlines()[-1])
        self.assertIsNone(snapshot['fault'])
        self.assertEqual(snapshot['resources']['out']['value'], 15)
        altered = json.loads((new_art / 't.json').read_text())
        variant = next(decl for decl in altered['decls'] if decl['id']['name'] == 'Mood')['members'][-1]
        variant['fallbackTree']['body']['nodes'][-1]['op']['construct']['names'] = ['New']
        (new_art / 't.json').write_text(json.dumps(altered))
        self.command(self.pipeline, new_art, script, 't', error='直接构造更早的变体')
        invalid = self.source('invalid.fox', 'module t : sim\nenum Mood { Idle else Mood.New, New }\n')
        self.emit('invalid', '2', [invalid], error='直接构造更早的变体')

    def test_numbering_and_split(self):
        old = self.source('old.fox', 'module t : sim\nfn score() -> i32 { 3 }\nfn change() -> i32 { 1 }\n')
        new = self.source('new.fox', 'module t : sim\nfn change() -> i32 { 2 + 4 }\nfn score() -> i32 { 3 }\n')
        old_art = self.emit('old', '1', [old]) / 't.json'
        raw = self.emit('new', '2', [new]) / 't.json'
        step = self.publish(raw, old_art, self.directory / 'publication.json', '2')['revisions'][0]
        score = [move for move in step['anchors'] if move['from']['decl']['name'] == 'score']
        self.assertGreater(len(score), 1)
        self.assertTrue(all(move['to'] == [move['from']] for move in score))
        before = next(decl for decl in json.loads(old_art.read_text())['decls'] if decl['id']['name'] == 'change')
        after = next(decl for decl in json.loads(raw.read_text())['decls'] if decl['id']['name'] == 'change')
        def anchor(decl, key):
            return {'decl': decl['id'], 'key': key}
        origin = anchor(before, before['body']['nodes'][0]['key'])
        destinations = [anchor(after, node['key']) for node in after['body']['nodes'][:2]]
        manual = self.source('manual.json', json.dumps([{'from': origin, 'to': destinations}]))
        publication = self.publish(raw, old_art, self.directory / 'split.json', '2', '--anchors', manual)
        found = next(move for move in publication['revisions'][0]['anchors'] if move['from'] == origin)
        self.assertEqual(len(found['to']), 2)
        self.assertTrue(all(target['key'].startswith('@') for target in found['to']))
        mod = self.source('patch.fox', 'module addon : sim\nuse t.*\npatch edit on change at .. > lit 1 { add 1 }\n')
        compiled = self.emit('compiled', '1', [old], '--mod', mod) / 'addon.json'
        report = json.loads(self.command(self.compiler, 'compat', old_art, self.directory / 'split.json', compiled).stdout)[0]
        self.assertTrue(any('分叉' in issue['message'] for issue in report['shape']))

    def test_emit_uses_published_default_anchor(self):
        old = self.source('old.fox', 'module t : sim\nfn score(x: i32 = 1) -> i32 { x }\n')
        new = self.source('new.fox', '''module t : sim
use std.game.*
phase p
struct OutState { n: i32 }
var out: OutState = default
fn score(x: i32 = 3) -> i32 { x }
system run in p { out.n = score() }
''')
        mod = self.source('patch.fox', '''module addon : sim
use t.*
patch edit on score at default > lit 3 { add 10 }
''')
        old_art = self.emit('old', '1', [old])
        new_art = self.emit('new', '2', [new], '--prior', old_art, '--mod', mod)
        patch = json.loads((new_art / 'addon.json').read_text())['patches'][0]
        self.assertTrue(patch['target']['key'].startswith('@'))
        proc = self.command(self.pipeline, new_art, self.source('script.json', '{"frames":1}'), 't', 'addon')
        self.assertNotIn('未装载', proc.stderr)
        self.assertEqual(json.loads(proc.stdout.splitlines()[-1])['resources']['out']['n'], 13)

    def test_new_module_starts_its_own_history(self):
        first = self.source('first.fox', 'module t : sim\nfn score(x: i32) -> i32 { x }\n')
        second = self.source('second.fox', 'module extra : sim\nfn more() -> i32 { 1 }\n')
        old_art = self.emit('old', '1', [first])
        new_art = self.emit('new', '2', [first, second], '--prior', old_art)
        self.assertEqual(len(json.loads((new_art / 't.json').read_text())['revisions']), 1)
        self.assertEqual(json.loads((new_art / 'extra.json').read_text()).get('revisions', []), [])
        (self.directory / 'empty').mkdir()
        self.emit('bad', '2', [first], '--prior', self.directory / 'empty', error='没有旧本体的制品')

    def test_default_roots_are_independent(self):
        old = self.source('old.fox', 'module t : sim\nfn score(x: i32 = 1, y: i32 = 2) -> i32 { x }\n')
        new = self.source('new.fox', 'module t : sim\nfn score(x: i32 = 1, y: i32 = 3) -> i32 { x + y }\n')
        first = self.emit('first', '1', [old])
        second = self.emit('second', '2', [new], '--prior', first)
        before, after = [json.loads((folder / 't.json').read_text())['decls'][0] for folder in (first, second)]
        before_defaults, after_defaults = [[slot['defaultRoot'] for slot in decl['api']['params']] for decl in (before, after)]
        self.assertEqual(before_defaults[0], after_defaults[0])
        self.assertNotEqual(before_defaults[1], after_defaults[1])
        self.assertEqual(before['body']['root'], after['body']['root'])

    def test_unchanged_anchor_survives_other_edits(self):
        prefix = '''module t : sim
use std.game.*
phase p
struct OutState { n: i32 }
var out: OutState = default
fn g(x: i32) -> i32 { x }
'''
        suffix = '\nsystem run in p { out.n = score() }\n'
        addon = self.source('addon.fox', 'module addon : sim\nuse t.*\npatch edit on score at call g { map(x) { x + 10 } }\n')
        cases = [
            ('g(3) + 1', 'g(3) + 2', 15),
            ('let v = 3; g(v) + 1', 'let extra = 2; let v = 3; g(v) + extra', 15),
            ('if true { g(3) } else { 1 }', 'if true { let extra = 2; g(3) + extra } else { 9 }', 15),
        ]
        for index, (before, after, expected) in enumerate(cases):
            with self.subTest(index=index):
                old = self.source('old.fox', prefix + 'fn score() -> i32 { ' + before + ' }' + suffix)
                new = self.source('new.fox', prefix + 'fn score() -> i32 { ' + after + ' }' + suffix)
                first = self.emit(f'old-{index}', '1', [old], '--mod', addon)
                second = self.emit(f'new-{index}', '2', [new], '--prior', first)
                module = json.loads((first / 'addon.json').read_text())
                target = module['patches'][0]['target']
                revision = json.loads((second / 't.json').read_text())['revisions'][-1]
                self.assertEqual(next(move['to'] for move in revision['anchors'] if move['from'] == target), [target])
                (second / 'addon.json').write_text(json.dumps(module))
                proc = self.command(self.pipeline, second, self.source('script.json', '{"frames":1}'), 't', 'addon')
                self.assertNotIn('未装载', proc.stderr)
                self.assertEqual(json.loads(proc.stdout.splitlines()[-1])['resources']['out']['n'], expected)

    def test_duplicate_subtrees_do_not_steal_an_identity(self):
        prefix = 'module t : sim\nfn g(x: i32) -> i32 { x }\n'
        old = self.source('old.fox', prefix + 'fn score() -> i32 { g(1); g(1); 0 }\n')
        new = self.source('new.fox', prefix + 'fn score() -> i32 { g(1); 0 }\n')
        addon = self.source('addon.fox', 'module addon : sim\nuse t.*\npatch edit on score at call g[2] { map(x) { x + 10 } }\n')
        first = self.emit('old', '1', [old], '--mod', addon)
        second = self.emit('new', '2', [new], '--prior', first)
        target = json.loads((first / 'addon.json').read_text())['patches'][0]['target']
        revision = json.loads((second / 't.json').read_text())['revisions'][-1]
        self.assertEqual(next(move['to'] for move in revision['anchors'] if move['from'] == target), [])

    def test_record_copy_reports_lost_capability(self):
        old = self.source('old.fox', 'module t : sim\nstruct Item { n: i32 }\n')
        new = self.source('new.fox', 'module t : sim\nunique struct Item { n: i32 }\n')
        addon = self.source('addon.fox', 'module addon : sim\nuse t.*\nfn score(x: ref Item) -> i32 { let y = x; y.n }\n')
        first = self.emit('old', '1', [old], '--mod', addon)
        second = self.emit('new', '2', [new], '--prior', first)
        report = json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', first / 'addon.json').stdout)[0]
        self.assertIsNone(report['composition'])
        self.assertTrue(any('当前类型不可复制' in issue['message'] for issue in report['shape']))

    def test_downstream_count_intervals(self):
        host = self.source('host.fox', 'module t : sim\nfn score(x: i32) -> i32 { x }\n')
        cases = [
            ('if x > 0 { next(x) } else { next(x + 1) }', {'min': 1, 'max': 1}),
            ('if x > 0 { next(x) + next(x + 1) } else { 0 }', {'min': 0, 'max': 2}),
            ('var count = 0; loop { if count >= x { break }; next(x); count += 1 }; next(x)', {'min': 1, 'max': None}),
            ('var count = 0; loop { if count >= x { break }; next(x); count += 1; if count == 1 { continue } }; next(x)', {'min': 1, 'max': None}),
            ('if false { next(x) } else { 0 }', {'min': 0, 'max': 0}),
        ]
        for index, (body, expected) in enumerate(cases):
            with self.subTest(index=index):
                addon = self.source('addon.fox', 'module addon : sim\nuse t.*\npatch edit on score { around(x) -> i32 { ' + body + ' } }\n')
                folder = self.emit(f'case-{index}', '1', [host], '--mod', addon)
                module = json.loads((folder / 'addon.json').read_text())
                self.assertEqual(module['imports'][0]['uses'], [{'wrap': {'downstreamCounts': expected}}])

    def test_old_name_and_cycle(self):
        old = self.source('old.fox', 'module t : sim\nfn old() -> i32 { 1 }\n')
        renamed = self.source('renamed.fox', 'module t : sim\nwas old fn new() -> i32 { 1 }\n')
        old_art = self.emit('old', '1', [old])
        new_art = self.emit('new', '2', [renamed], '--prior', old_art)
        for name, text, error in (
            ('occupied', 'fn new() -> i32 { 1 }\nfn old() -> i32 { 2 }', '旧名被占用'),
            ('cycle', 'was new fn old() -> i32 { 1 }', '改名成环'),
        ):
            source = self.source(name + '.fox', 'module t : sim\n' + text)
            self.emit(name, '3', [source], '--prior', new_art, error=error)

    def test_revision_graph_errors(self):
        host = self.source('host.fox', 'module t : sim\nfn score() -> i32 { 1 }\n')
        mod = self.source('mod.fox', 'module addon : sim\nuse t.*\npatch edit on score at .. > lit 1 { add 1 }\n')
        old_art = self.emit('old', '1', [host], '--mod', mod)
        new_art = self.emit('new', '2', [host], '--prior', old_art) / 't.json'
        original = json.loads(new_art.read_text())
        for edges, error in (([('1', '2'), ('1', '3')], '版本分叉'), ([('1', '3'), ('3', '1')], '身份账成环')):
            original['revisions'] = [dict(original['revisions'][0], prior=prior, later=later) for prior, later in edges]
            new_art.write_text(json.dumps(original))
            report = json.loads(self.command(self.compiler, 'compat', old_art / 't.json', new_art, old_art / 'addon.json').stdout)[0]
            self.assertTrue(any(error in issue['message'] for issue in report['shape']))

    def test_fallback_numbering(self):
        old = self.source('old.fox', 'module t : sim\nenum Mood { Idle, Rest else Mood.Idle }\n')
        changed = self.source('changed.fox', 'module t : sim\nenum Mood { Idle, Rest else { Mood.Idle } }\n')
        moved = self.source('moved.fox', 'module t : sim\nfn helper() -> i32 { 1 }\nenum Mood { Idle, Rest else { Mood.Idle } }\n')
        first = self.emit('first', '1', [old])
        second = self.emit('second', '2', [changed], '--prior', first)
        third = self.emit('third', '3', [moved], '--prior', second)

        def fallback(publication):
            return next(decl for decl in publication['decls'] if decl['id']['name'] == 'Mood')['members'][-1]['fallbackTree']

        first_tree = fallback(json.loads((first / 't.json').read_text()))
        second_tree = fallback(json.loads((second / 't.json').read_text()))
        third_publication = json.loads((third / 't.json').read_text())
        third_tree = fallback(third_publication)
        self.assertNotEqual(first_tree['body']['root'], second_tree['body']['root'])
        self.assertTrue(second_tree['body']['root'].startswith('@'))
        self.assertEqual(second_tree['body']['root'], third_tree['body']['root'])
        rewrites = [entry for entry in third_publication['revisions'][-1]['anchors']
                    if entry['from']['decl'] == second_tree['decl']]
        self.assertEqual(len(rewrites), len(second_tree['body']['nodes']))
        self.assertTrue(all(entry['to'] == [entry['from']] for entry in rewrites))
        self.command(self.pipeline, third, self.source('script.json', '{"frames":0}'), 't')

    def test_cross_package_signature_migration(self):
        old_types = self.source('old-types.fox', 'module data : sim\nstruct Item { n: i32 }\n')
        new_types = self.source('new-types.fox', 'module data : sim\nwas Item struct Value { n: i32 }\n')
        old_host = self.source('old-host.fox', '''module host : sim
use data.*
fn score(x: Item) -> i32 { x.n }
''')
        new_host = self.source('new-host.fox', '''module host : sim
use data.*
fn score(x: Value, bonus: i32 = 1) -> i32 { x.n + bonus }
''')
        addon = self.source('addon.fox', '''module addon : sim
use data.*
use host.*
patch wrap on score { around(x) -> i32 { next(x: x) + host.x.n } }
fn sample() -> i32 { score(Item { n: 3 }) }
''')
        old = self.emit('old', '1', [old_types, old_host], '--mod', addon)
        new = self.emit('new', '2', [new_types, new_host], '--prior', old)
        module = self.directory / 'addon.json'
        (old / 'addon.json').rename(module)
        for packages in (('host', 'data'), ('data', 'host')):
            old_order = self.directory / ('old-' + packages[0])
            new_order = self.directory / ('new-' + packages[0])
            old_order.mkdir()
            new_order.mkdir()
            for index, package in enumerate(packages):
                for source, destination in ((old, old_order), (new, new_order)):
                    (destination / f'{index}.json').write_bytes((source / f'{package}.json').read_bytes())
            report = json.loads(self.command(self.compiler, 'compat', old_order, new_order, module).stdout)[0]
            self.assertEqual(report['shape'], [])
            self.assertEqual(report['composition'], {'Ok': None})
            self.assertEqual(len(report['behavior']), 1)

    def test_shape_issues_survive_missing_identity(self):
        old = self.source('old.fox', '''module t : sim
fn gone() -> i32 { 1 }
fn score(x: i32) -> i32 { x }
''')
        new = self.source('new.fox', 'module t : sim\nfn score(x: bool, y: i32) -> i32 { y }\n')
        addon = self.source('addon.fox', '''module addon : sim
use t.*
fn sample() -> i32 { gone() + score(3) }
''')
        first = self.emit('old', '1', [old], '--mod', addon)
        second = self.emit('new', '2', [new], '--prior', first)
        report = json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', first / 'addon.json').stdout)[0]
        self.assertIsNone(report['composition'])
        messages = [issue['message'] for issue in report['shape']]
        self.assertEqual(len(messages), 3)
        for expected in ('删除', '参数 `x`', '新增参数 `y`'):
            self.assertTrue(any(expected in message for message in messages), messages)

    def test_named_call_anchor_checks_parameter_shape(self):
        old = self.source('old.fox', '''module t : sim
fn g(x: i32) -> i32 { x }
fn f() -> i32 { #site g(1) }
''')
        new = self.source('new.fox', '''module t : sim
fn g(x: bool) -> i32 { if x { 1 } else { 0 } }
fn f() -> i32 { #site g(true) }
''')
        addon = self.source('addon.fox', 'module addon : sim\nuse t.*\npatch edit on f at #site { map(x) { x + 1 } }\n')
        first = self.emit('first', '1', [old], '--mod', addon)
        second = self.emit('second', '2', [new], '--prior', first)
        report = json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', first / 'addon.json').stdout)[0]
        self.assertIsNone(report['composition'])
        self.assertEqual(len(report['shape']), 1)
        self.assertIn('参数 `x`', report['shape'][0]['message'])

    def test_added_own_parameter_checks_downstream_bound(self):
        old = self.source('old.fox', 'module t : sim\nfn score(x: i32) -> i32 { x }\n')
        new = self.source('new.fox', 'module t : sim\nfn score(x: i32, y: own i32 = 1) -> i32 { x + y }\n')
        cases = [
            ('if x > 0 { next(x) } else { next(x + 1) }', None),
            ('0', None),
            ('next(x) + next(x)', '上界为 2'),
            ('var count = 0; loop { if count >= x { break }; next(x); count += 1 }; next(x)', '没有可用的有限上界'),
        ]
        for index, (body, error) in enumerate(cases):
            with self.subTest(index=index):
                addon = self.source('addon.fox', 'module addon : sim\nuse t.*\npatch wrap on score { around(x) -> i32 { ' + body + ' } }\n')
                first = self.emit(f'first-{index}', '1', [old], '--mod', addon)
                second = self.emit(f'second-{index}', '2', [new], '--prior', first)
                def report():
                    return json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', first / 'addon.json').stdout)[0]
                result = report()
                path = first / 'addon.json'
                migrated = second / 'addon.json'
                migrated.write_bytes(path.read_bytes())
                script = self.source('script.json', '{"frames":1}')
                run = self.command(self.pipeline, second, script, 't', 'addon')
                self.assertEqual(len(result['behavior']), 1)
                if error is None:
                    self.assertEqual(result['shape'], [])
                    self.assertEqual(result['composition'], {'Ok': None})
                    self.assertNotIn('未装载', run.stderr)
                else:
                    self.assertEqual(len(result['shape']), 1)
                    self.assertIn('新增 own 参数 `y`', result['shape'][0]['message'])
                    self.assertIn(error, result['shape'][0]['message'])
                    self.assertIsNone(result['composition'])
                    self.assertIn(error, run.stderr)
                if index == 2:
                    module = json.loads(path.read_text())
                    module['imports'][0]['uses'][0]['wrap']['downstreamCounts'] = {'min': 1, 'max': 1}
                    path.write_text(json.dumps(module))
                    self.assertIn('重复移交', report()['composition']['Err'])
                if index == 3:
                    module = json.loads(path.read_text())
                    module['imports'][0]['uses'][0]['wrap']['downstreamCounts'] = [1]
                    path.write_text(json.dumps(module))
                    self.assertIn(error, report()['shape'][0]['message'])

    def test_added_own_parameter_at_call_anchor(self):
        old = self.source('old.fox', 'module t : sim\nfn g(x: i32) -> i32 { x }\nfn f() -> i32 { #site g(1) }\n')
        new = self.source('new.fox', 'module t : sim\nfn g(x: i32, y: own i32 = 1) -> i32 { x + y }\nfn f() -> i32 { #site g(1) }\n')
        for index, body in enumerate(('next(x)', 'next(x) + next(x)')):
            with self.subTest(body=body):
                addon = self.source('addon.fox', 'module addon : sim\nuse t.*\npatch wrap on f at #site { around(x) -> i32 { ' + body + ' } }\n')
                first = self.emit(f'first-{index}', '1', [old], '--mod', addon)
                second = self.emit(f'second-{index}', '2', [new], '--prior', first)
                report = json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', first / 'addon.json').stdout)[0]
                self.assertEqual(len(report['behavior']), 1)
                self.assertIn('site', report['behavior'][0]['message'])
                if index == 0:
                    self.assertEqual(report['shape'], [])
                    self.assertEqual(report['composition'], {'Ok': None})
                else:
                    self.assertEqual(len(report['shape']), 1)
                    self.assertIn('site', report['shape'][0]['target'])
                    self.assertIn('新增 own 参数 `y`', report['shape'][0]['message'])

    def test_captured_local_relocated_and_checked(self):
        header = 'module t : sim\nuse std.game.*\nphase p\nstruct OutState { n: i32 }\nvar out: OutState = default\n'
        driver = '\nsystem run in p { out.n = score() }\n'
        old = self.source('old.fox', header + 'fn score() -> i32 { var rate = 4; #site (1 + 2) }' + driver)
        addon = self.source('addon.fox', '''module addon : sim
use t.*
patch edit on score at expr #site {
    before { host.rate += 1 }
    map(value) { value + host.rate }
}
''')
        first = self.emit('first', '1', [old], '--mod', addon)
        script = self.source('script.json', '{"frames":1}')
        prior = json.loads((first / 'addon.json').read_text())['patches'][0]['api']['captures'][0]['key']
        cases = (
            ('let extra = 0; var rate = 4; #site (1 + 2)', None),
            ('let rate = 4; #site (1 + 2)', '不再可写'),
            ('if true { var rate = 4 }; #site (1 + 2)', '不可见'),
            ('#site (1 + 2)', '删除'),
        )
        for index, (body, error) in enumerate(cases):
            with self.subTest(index=index):
                new = self.source('new.fox', header + 'fn score() -> i32 { ' + body + ' }' + driver)
                second = self.emit(f'new-{index}', '2', [new], '--prior', first)
                report = json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', first / 'addon.json').stdout)[0]
                (second / 'addon.json').write_bytes((first / 'addon.json').read_bytes())
                run = self.command(self.pipeline, second, script, 't', 'addon')
                if error is None:
                    self.assertEqual(report['shape'], [])
                    self.assertEqual(report['composition'], {'Ok': None})
                    ledger = json.loads((second / 't.json').read_text())['revisions'][-1]['bindings']
                    move = next(item for item in ledger if item['from']['slot'] == prior)
                    self.assertNotEqual(move['to'][0]['slot'], prior)
                    self.assertNotIn('未装载', run.stderr)
                    self.assertEqual(json.loads(run.stdout.splitlines()[-1])['resources']['out']['n'], 8)
                else:
                    self.assertTrue(any(error in item['message'] for item in report['shape']), report)
                    self.assertIsNone(report['composition'])
                    self.assertIn(error, run.stderr)

    def test_synchronous_import_through_local_call(self):
        old = self.source('old.fox', 'module t : sim\nfn work() { }\n')
        new = self.source('new.fox', 'module t : sim\nfn work() { yield }\n')
        addon = self.source('addon.fox', 'module addon : sim\nuse t.*\nfn helper() { work() }\nfn synchronous() nosuspend { helper() }\n')
        first = self.emit('first', '1', [old], '--mod', addon)
        second = self.emit('second', '2', [new], '--prior', first)
        module = json.loads((first / 'addon.json').read_text())
        calls = [entry for entry in module['imports'] if entry['target']['name'] == 'work']
        self.assertEqual(len(calls), 1)
        self.assertFalse(calls[0]['allowed']['suspend'])
        report = json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', first / 'addon.json').stdout)[0]
        self.assertEqual(len(report['shape']), 1)
        self.assertIn('效果超出引入上限', report['shape'][0]['message'])
        self.assertIsNone(report['composition'])

    def test_capture_use_is_read_or_write(self):
        header = '''module t : sim
use std.game.*
phase p
struct OutState { n: i32 }
var out: OutState = default
struct Rate { n: i32 }
fn bump(x: inout i32) { x += 1 }
'''
        driver = '\nsystem run in p { out.n = score() }\n'
        old = self.source('old.fox', header + 'fn score() -> i32 { var rate = Rate { n: 4 }; #site (1 + 2) }' + driver)
        new = self.source('new.fox', header + 'fn score() -> i32 { let rate = Rate { n: 4 }; #site (1 + 2) }' + driver)
        read = self.source('read.fox', 'module read : sim\nuse t.*\npatch edit on score at expr #site { map(value) { value + host.rate.n } }\n')
        write = self.source('write.fox', 'module write : sim\nuse t.*\npatch edit on score at expr #site { before { alias n = host.rate.n; bump(&n) } }\n')
        first = self.emit('first', '1', [old], '--mod', read, '--mod', write)
        second = self.emit('second', '2', [new], '--prior', first)
        script = self.source('script.json', '{"frames":1}')
        for module, error in [('read', None), ('write', '不再可写')]:
            with self.subTest(module=module):
                artifact = first / f'{module}.json'
                report = json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', artifact).stdout)[0]
                (second / artifact.name).write_bytes(artifact.read_bytes())
                run = self.command(self.pipeline, second, script, 't', module)
                if error:
                    self.assertTrue(any(error in issue['message'] for issue in report['shape']), report)
                    self.assertIn(error, run.stderr)
                else:
                    self.assertEqual(report['shape'], [])
                    self.assertEqual(report['composition'], {'Ok': None})
                    self.assertNotIn('未装载', run.stderr)
                    self.assertEqual(json.loads(run.stdout.splitlines()[-1])['resources']['out']['n'], 7)

    def test_match_binding_capture(self):
        header = '''module t : sim
use std.game.*
phase p
struct OutState { n: i32 }
var out: OutState = default
enum Mood { Idle, Active(i32) }
fn make() -> Mood { Mood.Active(4) }
'''
        driver = '\nsystem run in p { out.n = score() }\n'
        old = self.source('old.fox', header + 'fn score() -> i32 { #matched (match make() { Mood.Idle => 0, Mood.Active(rate) => #site (1 + 2) }) }' + driver)
        new = self.source('new.fox', header + 'fn score() -> i32 { let extra = 9; #matched (match make() { Mood.Idle => extra, Mood.Active(rate) => #site (1 + 2) }) }' + driver)
        addon = self.source('addon.fox', 'module addon : sim\nuse t.*\npatch edit on score at expr #site { map(value) { value + host.rate } }\n')
        self.check_capture_migration(old, new, addon, 7)

    def test_conditional_binding_capture(self):
        header = '''module t : sim
use std.game.*
phase p
struct OutState { n: i32 }
var out: OutState = default
fn rate() -> i32? { 4 }
'''
        driver = '\nsystem run in p { out.n = score() }\n'
        before = 'fn score() -> i32 { #guarded (if let rate = rate(), rate > 0 { #site (1 + 2) } else { 0 }) }'
        old = self.source('old.fox', header + before + driver)
        new = self.source('new.fox', header + before.replace('#guarded', 'let extra = 9; #guarded') + driver)
        addon = self.source('addon.fox', 'module addon : sim\nuse t.*\npatch edit on score at expr #site { map(value) { value + host.rate } }\n')
        self.check_capture_migration(old, new, addon, 7)

    def test_function_value_keeps_effect_limit(self):
        header = 'module t : sim\nstruct OutState { n: i32 }\nvar out: OutState = default\n'
        old = self.source('old.fox', header + 'fn work() -> i32 { 1 }\n')
        new = self.source('new.fox', header + 'fn work() -> i32 { out.n }\n')
        addon = self.source('addon.fox', 'module addon : sim\nuse t.*\nfn use_value() -> i32 { let value = work; value() }\n')
        first = self.emit('first', '1', [old], '--mod', addon)
        second = self.emit('second', '2', [new], '--prior', first)
        artifact = first / 'addon.json'
        report = json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', artifact).stdout)[0]
        self.assertTrue(any('效果超出引入上限' in issue['message'] for issue in report['shape']), report)
        self.assertIsNone(report['composition'])
        (second / artifact.name).write_bytes(artifact.read_bytes())
        script = self.source('script.json', '{"frames":1}')
        run = self.command(self.pipeline, second, script, 't', 'addon')
        self.assertIn('未装载', run.stderr)

    def test_closure_capture_reordered_or_deleted(self):
        header = 'module t : sim\nuse std.game.*\nphase p\nstruct OutState { n: i32 }\nvar out: OutState = default\n'
        driver = '\nsystem run in p { out.n = score(4, 8) }\n'
        before = 'fn score(a: i32, b: i32) -> i32 { let cb = fn() { let unused = a + b; #site (1 + 2) }; cb() }'
        addon = self.source('addon.fox', 'module addon : sim\nuse t.*\npatch edit on score at .. > fn > body > .. > lit 1 { map(value) { value + host.a } }\n')
        old = self.source('old.fox', header + before + driver)
        for expression, expected in [('b + a', 7), ('b', '删除')]:
            with self.subTest(expression=expression):
                new = self.source('new.fox', header + before.replace('a + b', expression) + driver)
                self.check_capture_migration(old, new, addon, expected, name=f'case-{expected}')

    def check_capture_migration(self, old, new, addon, expected, name='case'):
        first = self.emit(f'{name}-first', '1', [old], '--mod', addon)
        second = self.emit(f'{name}-second', '2', [new], '--prior', first)
        script = self.source('script.json', '{"frames":1}')
        artifact = first / 'addon.json'
        report = json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', artifact).stdout)[0]
        (second / artifact.name).write_bytes(artifact.read_bytes())
        run = self.command(self.pipeline, second, script, 't', 'addon')
        if isinstance(expected, str):
            self.assertTrue(any(expected in issue['message'] for issue in report['shape']), report)
            self.assertIn(expected, run.stderr)
        else:
            self.assertEqual(report['shape'], [])
            self.assertEqual(report['composition'], {'Ok': None})
            self.assertNotIn('未装载', run.stderr)
            self.assertEqual(json.loads(run.stdout.splitlines()[-1])['resources']['out']['n'], expected)

    def test_pure_lambda_import(self):
        old = self.source('old.fox', 'module t : sim\nstruct DataState { n: i32 }\nvar data: DataState = default\nfn work() -> i32 { 1 }\n')
        new = self.source('new.fox', 'module t : sim\nstruct DataState { n: i32 }\nvar data: DataState = default\nfn work() -> i32 { data.n }\n')
        addon = self.source('addon.fox', 'module addon : sim\nuse t.*\nfn run() -> i32 { let callback = fn() -> i32 { work() }; callback() }\n')
        first = self.emit('first', '1', [old], '--mod', addon)
        second = self.emit('second', '2', [new], '--prior', first)
        module = json.loads((first / 'addon.json').read_text())
        call = next(entry for entry in module['imports'] if entry['target']['name'] == 'work')
        self.assertEqual(call['allowed'], {'read': False, 'write': False, 'suspend': False, 'external': False})
        report = json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', first / 'addon.json').stdout)[0]
        self.assertEqual(len(report['shape']), 1)
        self.assertIn('效果超出引入上限', report['shape'][0]['message'])

    def test_added_variant_warns_at_tuple_comparison(self):
        old = self.source('old.fox', 'module t : sim\nenum Mood { Idle, Active }\n')
        new = self.source('new.fox', 'module t : sim\nenum Mood { Idle, Active, Rest else Mood.Idle }\n')
        addon = self.source('addon.fox', 'module addon : sim\nuse t.*\nfn equal(a: Mood, b: Mood) -> bool { (a, 1) == (b, 1) }\n')
        first = self.emit('first', '1', [old], '--mod', addon)
        second = self.emit('second', '2', [new], '--prior', first)
        report = json.loads(self.command(self.compiler, 'compat', first / 't.json', second / 't.json', first / 'addon.json').stdout)[0]
        self.assertEqual(report['shape'], [])
        self.assertEqual(report['composition'], {'Ok': None})
        self.assertEqual(len(report['behavior']), 1)
        self.assertTrue(report['behavior'][0]['target'].startswith('addon::equal @ '))
        self.assertIn('比较的枚举 t::Mood 新增了变体', report['behavior'][0]['message'])

    def test_stream_workload(self):
        standard = [ROOT / 'std' / f'{name}.fox' for name in ('core', 'game', 'shell', 'bits', 'math')]
        prior = sorted((ROOT / 'bench/stream/base').glob('*.fox'))
        later = []
        for source in prior:
            text = source.read_text().replace('metrics.credit', 'metrics.tokens')
            if source.stem == 'model':
                text = text.replace('Open, Paused }', 'Open, Paused, Offline else Mode.Paused }')
                text = text.replace('credit: i32', 'tokens was credit: i32')
            if source.stem == 'transform':
                text = text.replace('delta: i32)', 'delta: i32, offset: i32 = 0)')
                text = text.replace('delta + lower', 'delta + offset + lower')
                text = text.replace('Mode.Open => true', 'Mode.Open => true\n        Mode.Offline => false')
            if source.stem == 'commands':
                start = text.index('fn write_save(')
                stop = text.index('fn request_save(', start)
                text = text[:start] + text[stop:]
                text = text.replace('        write_save(move ticket, slot)', '        shell.write_save(move ticket, slot, snapshot())')
            later.append(self.source(source.name, text))
        old_art = self.emit('demo-old', '1', standard + prior)
        new_art = self.emit('demo-new', '2', standard + later, '--prior', old_art)
        modules = []
        for mod in sorted((ROOT / 'bench/stream/mods').glob('*.fox')):
            folder = self.emit('demo-' + mod.stem, '1', standard + prior, '--mod', mod)
            modules.append(folder / (mod.stem + '.json'))
        reports = json.loads(self.command(self.compiler, 'compat', old_art, new_art, *modules).stdout)
        self.assertEqual(len(reports), 8)
        print(json.dumps(reports, ensure_ascii=False, indent=2))
        failures = {report['module'] for report in reports if report['composition'] != {'Ok': None}}
        self.assertEqual(failures, {'redirect'})
        normalize = next(report for report in reports if report['module'] == 'normalize')
        self.assertEqual(normalize['shape'], [])
        module_path = next(path for path in modules if path.stem == 'normalize')
        patch = next(patch for patch in json.loads(module_path.read_text())['patches'] if patch['id']['name'] == 'paused')
        target = patch['target']
        revision = json.loads((new_art / 'stream.transform.json').read_text())['revisions'][-1]
        self.assertEqual(next(move['to'] for move in revision['anchors'] if move['from'] == target), [target])
        self.assertTrue(any(report['module'] == 'bias' and report['behavior'] for report in reports))
        self.assertTrue(any(report['module'] == 'ratio' and report['behavior'] for report in reports))


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('compiler', type=Path)
    parser.add_argument('pipeline', type=Path)
    args, rest = parser.parse_known_args()
    Lineage.compiler = args.compiler.resolve()
    Lineage.pipeline = args.pipeline.resolve()
    unittest.main(argv=[__file__, *rest])
