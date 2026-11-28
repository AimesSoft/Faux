"""核对两个最终 arm64 镜像；只在本体目标文件标明的重定位处消去地址位。"""
import json
import re
import subprocess
import sys
from pathlib import Path


def decode(tool, image):
    listing = subprocess.check_output([tool, '-dr', image], text=True)
    symbols = subprocess.check_output([Path(tool).with_name('llvm-nm'), '-n', image], text=True)
    regions = {int(address, 16): name for address, name in re.findall(
        r'^([\da-f]+) [tT] (_region(?:\d+|_entry))$', symbols, re.M)}
    result, relocs = {}, {}
    for line in listing.splitlines():
        header = re.fullmatch(r'([0-9a-f]+) <([^>]+)>:', line)
        if header:
            symbol = regions.get(int(header[1], 16), header[2])
            body = result.setdefault(symbol, [])
            continue
        instruction = re.match(r'\s*([\da-f]+):\s+([\da-f]{8})\s', line)
        if instruction:
            body.append(int(instruction[2], 16))
        relocation = re.match(r'\s*([\da-f]+):\s+ARM64_RELOC_(\w+)\s+(\S+)', line)
        if relocation:
            relocs[symbol, len(body)-1] = relocation.groups()[1:]
    return result, relocs


def main():
    tool, spec, obj, sealed, patched = sys.argv[1:]
    names = ['_region' + str(n) for n in json.loads(Path(spec).read_text())['symbols'].values()] + ['_region_entry']
    original, relocs = decode(tool, obj)
    left, right = (decode(tool, image)[0] for image in (sealed, patched))
    masks = dict(PAGE21=0x60ffffe0, PAGEOFF12=0x003ffc00, BRANCH26=0x03ffffff,
                 GOT_LOAD_PAGE21=0x60ffffe0, GOT_LOAD_PAGEOFF12=0x003ffc00)
    bad, removed = [], []
    for name in names:
        if not original[name]:
            raise ValueError(f'目标文件没有区域体：{name}')
        if name not in left and name not in right:
            removed.append(name)
            continue
        first, second = left.get(name, []), right.get(name, [])
        if not first or len(first) != len(second) or len(first) != len(original[name]):
            bad.append(name)
            continue
        for index, (base, patch) in enumerate(zip(first, second)):
            if base == patch:
                continue
            reloc, _ = relocs.get((name, index), ('', ''))
            if (base ^ patch) & ~masks.get(reloc, 0):
                bad.append(name)
                break
    print(json.dumps(dict(total=len(names), removed=removed, different=bad), indent=2))
    return bool(bad)


if __name__ == '__main__':
    raise SystemExit(main())
