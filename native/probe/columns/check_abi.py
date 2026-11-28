"""用静态宿主入口的机器码核实上下文传参；不依赖 LLVM IR 的参数名。"""
import argparse
import json
import re
import subprocess


def check(tool, binary, symbol, enter, call, leave):
    listing = subprocess.check_output([tool, '-dr', '--disassemble-symbols=' + symbol, binary], text=True)
    section = listing.split('<' + symbol + '>:', 1)[1]
    entered = re.search(enter, section)
    called = re.search(call, section[entered.end():]) if entered else None
    returned = re.search(leave, section[entered.end()+called.end():]) if called else None
    if not returned:
        raise ValueError('没有找到按约定传递并恢复上下文寄存器的调用序列')
    return [entered[0], called[0], returned[0]]


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ('objdump', 'arm', 'x86'):
        parser.add_argument(key)
    args = parser.parse_args()
    print(json.dumps(dict(arm64=check(args.objdump, args.arm, '_region_entry', r'mov\s+x20, x1',
                                      r'ARM64_RELOC_BRANCH26\s+_region\d+', r'ldp\s+x20, x19, \[sp\]'),
                          x86=check(args.objdump, args.x86, 'region_entry', r'movq\s+%rsi, %r13',
                                    r'R_X86_64_PLT32\s+region\d+', r'popq\s+%r13')), indent=2))
