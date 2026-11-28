import argparse
import ctypes
import itertools
import json
import math
import os
from pathlib import Path
import re
import subprocess

from program_verify import ROOT, OUTPUT, modules


def run(*command):
    return subprocess.check_output(command, text=True)


def machine(image):
    text = run('xcrun', 'llvm-objdump', '-d', '--symbolize-operands', image)
    functions = {}
    body = None
    for line in text.splitlines():
        heading = re.match(r'^[0-9a-f]+ <([^>]+)>:', line)
        if heading:
            name = heading[1]
            if name.startswith(('L', '_OUTLINED_FUNCTION')):
                continue
            body = functions.setdefault(name, [])
        if body is None:
            continue
        inst = re.match(r'\s*[0-9a-f]+:\s+([0-9a-f]{8})\s+(.*)', line)
        if inst:
            word, asm = inst.groups()
            callee = re.search(r'<([^>]+)>', asm)
            body.append('bl ' + callee[1] if asm.startswith('bl\t') and callee else word)
    return functions


def compiler_frames(library, sources, frames):
    lib = ctypes.CDLL(str(library))
    lib.faux_alloc.argtypes = [ctypes.c_size_t]
    lib.faux_alloc.restype = ctypes.c_void_p
    lib.faux_request.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
    lib.faux_request.restype = ctypes.c_void_p
    lib.faux_reply_len.argtypes = []
    lib.faux_reply_len.restype = ctypes.c_size_t

    def request(**fields):
        data = json.dumps(fields, ensure_ascii=False).encode()
        address = lib.faux_alloc(len(data))
        ctypes.memmove(address, data, len(data))
        reply = lib.faux_request(address, len(data))
        return json.loads(ctypes.string_at(reply, lib.faux_reply_len()))

    initial = request(op='load', setup='tidegarden.setup.new_game',
                      files=[dict(path=str(path), text=path.read_text(), mod=False) for path in sources])
    if initial.get('errors') or initial.get('fault'):
        raise ValueError(f'参考编译器开局失败：{initial}')
    for _ in range(frames):
        result = request(op='step', inputs=[])
        yield result
        if result['fault'] is not None:
            return


def equal(left, right):
    if isinstance(left, dict) and isinstance(right, dict):
        return left.keys() == right.keys() and all(equal(left[key], right[key]) for key in left)
    if isinstance(left, list) and isinstance(right, list):
        return len(left) == len(right) and all(equal(a, b) for a, b in zip(left, right))
    if isinstance(left, float) or isinstance(right, float):
        return (type(left) in (float, int) and type(right) in (float, int)
                and math.isclose(left, right, abs_tol=1e-9, rel_tol=0))
    return type(left) is type(right) and left == right


def compare_reference(pipeline, library, out, script, sources, frames):
    def normalize(fault):
        if fault is not None:
            return [fault[key] for key in ('kind', 'frame', 'segment', 'semanticSite')]

    with subprocess.Popen([pipeline, out, script, *modules(sources), '--mods'], text=True,
                          stdout=subprocess.PIPE) as process:
        count = 0
        try:
            for count, (line, expected) in enumerate(itertools.zip_longest(
                    process.stdout, compiler_frames(library, sources, frames)), 1):
                if line is None or expected is None:
                    raise ValueError('裁判之间的快照数量不同')
                actual = json.loads(line)
                for snapshot in (actual, expected):
                    snapshot['fault'] = normalize(snapshot['fault'])
                    snapshot['viewErrors'] = [normalize(fault) for fault in snapshot['viewErrors']]
                bad = [key for key in actual.keys() | expected.keys()
                       if key not in actual or key not in expected or not equal(actual[key], expected[key])]
                if bad:
                    (out / 'reference-mismatch.json').write_text(json.dumps(
                        {key: [actual.get(key), expected.get(key)] for key in bad}, ensure_ascii=False, indent=2) + '\n')
                    raise ValueError(f'两种裁判第 {count} 帧字段不一致：{bad}')
        finally:
            if process.poll() is None:
                process.terminate()
                process.stdout.close()
        if process.wait() or count != frames:
            raise ValueError(f'裁判只完成 {count}/{frames} 帧')
    report = dict(frames=count, compiler='与 fauxc run 共用的参考会话 API')
    (out / 'reference.json').write_text(json.dumps(report, ensure_ascii=False) + '\n')
    print(json.dumps(report, ensure_ascii=False), flush=True)


def build_linked(out, target, program, script, modules, link_ios):
    directory = out / 'static'
    directory.mkdir(exist_ok=True)
    alternate = directory / 'alternate'
    alternate.mkdir(exist_ok=True)
    run(program, 'emit-static', out, script, directory, *modules)
    run(program, 'emit-static-alt', out / 'alternate', script, alternate, *modules)

    def compile_image(source, destination):
        run('clang', '-O3', '-Wno-override-module', '-c', source, '-o', destination)

    primary = directory / 'program.ll'
    other = alternate / 'program.ll'
    declarations = {line for line in primary.read_text().splitlines() if line.startswith('declare ')}
    combined = directory / 'patch-capable.ll'
    combined.write_text(primary.read_text() + '\n' + '\n'.join(
        line for line in other.read_text().splitlines() if line not in declarations) + '\n')
    env = dict(os.environ, N6_LINKED=str(directory / 'linked.json'), N6_ALTERNATE=str(alternate / 'linked.json'))
    paths = {}
    ir = {}
    for source, name in ((primary, 'sealed-only'), (combined, 'patch-capable')):
        image = directory / name
        obj = image.with_suffix('.o')
        llvm = image.with_suffix('.opt.ll')
        compile_image(source, obj)
        run('clang', '-O3', '-Wno-override-module', '-S', '-emit-llvm', source, '-o', llvm)
        ir[name] = {
            match[1]: match[0] for match in re.finditer(r'^define [^\n]*?@(\w+)\([^\n]*\n.*?^}', llvm.read_text(), re.M | re.S)
        }
        command = ['rustc', '--edition=2024', '-O', '-L', f'dependency={target / "deps"}',
                   '--extern', f'faux_native={target / "libfaux_native.rlib"}', '-C', f'link-arg={obj}',
                   '-C', 'link-arg=-Wl,-dead_strip', ROOT / 'native' / 'linked_main.rs', '-o', image]
        if name == 'patch-capable':
            command.extend(['--cfg', 'patch_capable'])
        subprocess.run(command, env=env, check=True)
        paths[name] = image
    baseline, patched = paths.values()
    initial = json.loads(run(baseline, '3'))
    if initial != json.loads(run(patched, '3')) or initial == json.loads(run(patched, '--alternate', '3')):
        raise ValueError('两套静态入口的本体或替代结果不符')
    if re.search(r'\b_(?:dlopen|dlsym|alternate_region\d+)', run('nm', baseline)):
        raise ValueError('封闭入口链接了装载器或替代区域')
    symbols = json.loads((directory / 'symbols.json').read_text())
    names = {f'region{index}' for index in symbols.values()} | {'region_entry'}
    # 已内联且被链接器删除的符号只在其实际入口及调用者出现。
    left, right = machine(baseline), machine(patched)
    retained = {name[1:] for name in left if name[1:] in names}
    removed = names - retained
    if any(not left[f'_{name}'] for name in retained) or any(f'_{name}' in right for name in removed):
        raise ValueError('两个链接镜像的原生区域保留情况不一致')
    changed = sorted(name for name in retained if left[f'_{name}'] != right.get(f'_{name}'))
    objects = [machine(directory / (name + '.o')) for name in ('sealed-only','patch-capable')]
    for name in sorted(removed):
        symbol = '_' + name
        if not objects[0].get(symbol) or objects[0][symbol] != objects[1].get(symbol):
            changed.append(name)
    strip_md = lambda text: re.sub(r'(!|#)\d+', r'\1编号', text)
    different_ir = sorted(name for name in names if strip_md(ir['sealed-only'][name]) != strip_md(ir['patch-capable'][name]))
    ios_object = directory / 'sealed-only-ios.o'
    run('xcrun', '--sdk', 'iphoneos', 'clang', '-target', 'arm64-apple-ios', '-O3',
        '-Wno-override-module', '-c', primary, '-o', ios_object)
    ios_binary = None
    if link_ios:
        cargo_target = target.parent
        subprocess.run(['cargo', 'build', '--manifest-path', os.environ.get('N6_MANIFEST', ROOT / 'native' / 'Cargo.toml'), '--lib',
                        '--release', '--offline', '--locked', '--target', 'aarch64-apple-ios'],
                       env=dict(env, CARGO_TARGET_DIR=str(cargo_target)), check=True)
        ios = cargo_target / 'aarch64-apple-ios' / 'release'
        ios_binary = directory / 'sealed-only-ios'
        subprocess.run(['rustc', '--edition=2024', '--target', 'aarch64-apple-ios', '-O',
                        '-L', f'dependency={ios / "deps"}', '-L', f'dependency={target / "deps"}',
                        '--extern', f'faux_native={ios / "libfaux_native.rlib"}', '-C', f'link-arg={ios_object}',
                        '-C', 'link-arg=-Wl,-dead_strip', ROOT / 'native' / 'linked_main.rs', '-o', ios_binary],
                       env=dict(env, SDKROOT=run('xcrun', '--sdk', 'iphoneos', '--show-sdk-path').strip()), check=True)
        (directory / 'ios-platform.txt').write_text(run('xcrun', 'vtool', '-show-build', ios_binary))
    report = dict(regions=len(symbols), emitted=len(retained), removed_in_both=sorted(removed), machine_equal=len(names) - len(changed),
                  machine_differing=changed, ir_equal=len(names) - len(different_ir), ir_differing=different_ir,
                  smoke_frames=3, ios_object=ios_object.name, ios_executable=ios_binary.name if ios_binary else None)
    (directory / 'result.json').write_text(json.dumps(report, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps(report, ensure_ascii=False), flush=True)
    return changed or different_ir


def main():
    parser = argparse.ArgumentParser(description='真实 demo 制品、热代码与 iOS 编译验证')
    target = Path(os.environ.get('CARGO_TARGET_DIR', '/tmp/N6-program-target')) / 'release'
    parser.add_argument('--compiler', type=Path, default=target / 'fauxc')
    parser.add_argument('--program', type=Path, default=target / 'program')
    parser.add_argument('--frames', type=int, default=2000)
    parser.add_argument('--emit-only', action='store_true')
    parser.add_argument('--reference', action='store_true')
    parser.add_argument('--without-tasks', action='store_true')
    parser.add_argument('--static', action='store_true')
    parser.add_argument('--link-ios', action='store_true')
    args = parser.parse_args()
    out = OUTPUT / ('demo-no-tasks' if args.without_tasks else 'demo-with-tasks')
    out.mkdir(parents=True, exist_ok=True)
    script = out / 'script.json'
    script.write_text(json.dumps(dict(frames=args.frames, call='tidegarden.setup.new_game')))
    std = [ROOT / 'std' / f'{name}.fx' for name in ('core', 'shell', 'tide')]
    game = sorted((ROOT / 'demo/src/game').glob('*.fx'))
    rays = next(path for path in game if path.name == 'rays.fx')
    replacement = out / rays.name
    no_task, definitions = re.subn(r'^task swim\([^\n]+\{\n[\s\S]*?^}\n', '', rays.read_text(), flags=re.M)
    no_task, starts = re.subn(r'^    start swim\(id\)\n', '', no_task, flags=re.M)
    if (definitions, starts) != (1, 1):
        raise ValueError('去任务源码变换的目标不是唯一的')
    if args.without_tasks:
        replacement.write_text(no_task)
    sources = std + [replacement if args.without_tasks and path == rays else path for path in game]
    run(args.compiler, 'emit', *sources, '-o', out)
    module_names = modules(sources)
    run(args.program, 'emit', out, script, out, *module_names)
    run('xcrun', '--sdk', 'iphoneos', 'clang', '-target', 'arm64-apple-ios', '-O3',
        '-Wno-override-module', '-c', out / 'program.ll', '-o', out / 'program-ios.o')

    alternate = out / 'alternate'
    alternate.mkdir(exist_ok=True)
    currents = next(path for path in game if path.name == 'currents.fx')
    replacement = alternate / currents.name
    changed, count = re.subn(r'^const tide_speed: fix = 0\.002$', 'const tide_speed: fix = 0.003', currents.read_text(), flags=re.M)
    if count != 1:
        raise ValueError('替代版本的本体常量不唯一')
    replacement.write_text(changed)
    run(args.compiler, 'emit', *[replacement if path == currents else path for path in sources], '-o', alternate)
    run(args.program, 'emit-alt', alternate, script, alternate, *module_names)
    base_ir = (out / 'program.ll').read_text()
    alt_ir = (alternate / 'program.ll').read_text()
    declarations = {line for line in base_ir.splitlines() if line.startswith('declare ')}
    combined = out / 'with-alternate.ll'
    combined.write_text(base_ir + '\n' + '\n'.join(line for line in alt_ir.splitlines() if line not in declarations) + '\n')
    sealed = out / 'sealed-object.dylib'
    patched = out / 'with-alternate-object.dylib'
    for source, destination in ((out / 'program.ll', sealed), (combined, patched)):
        run('clang', '-O3', '-Wno-override-module', '-dynamiclib', source, '-o', destination)
    baseline, variant = machine(sealed), machine(patched)
    symbols = json.loads((out / 'symbols.json').read_text())
    changed = [name for name, index in symbols.items()
               if not baseline[f'_region{index}'] or baseline[f'_region{index}'] != variant[f'_region{index}']]
    report = dict(regions=len(symbols), equal=len(symbols) - len(changed), differing=changed,
                  comparison='分别优化构建，不包含调度器或版本选择器')
    (out / 'linked-objects.json').write_text(json.dumps(report, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps(report, ensure_ascii=False), flush=True)
    if args.static or args.link_ios:
        changed.extend(build_linked(out, target, args.program, script, module_names, args.link_ios))
    if args.reference:
        compare_reference(target / 'faux-pipeline', target / 'libfaux_web.dylib', out, script, sources, args.frames)
    if not args.emit_only:
        result = run(args.program, 'compare', out, script, out, *module_names)
        (out / 'comparison.json').write_text(result)
        print(result, end='')
    return int(bool(changed))


if __name__ == '__main__':
    raise SystemExit(main())
