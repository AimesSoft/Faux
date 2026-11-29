"""为库生成核心和同源的 Rust 操作码映射。"""
from pathlib import Path
import sys

from full import LIBRARY_LOOPS, LIBRARY_SEQUENCES, LIBRARY_WORD_LEAF, sequence_name, source

ir, output = map(Path, sys.argv[1:3])
region_v2 = sys.argv[3:] == ['--region-v2']
core, report = source(ir.read_text(encoding='utf-8'), library=True, region_v2=region_v2)
core = (core.replace('u64 imm; } Instruction;', 'u64 imm; void *handler; } Instruction;')
    .replace('handlers[next->opcode]', '((Handler *)next->handler)')
    .replace('handlers[ins->opcode]', '((Handler *)ins->handler)')
    .replace('unsigned lab_full(Context', 'unsigned faux_portable_enter(Context'))
indices = {row['name']: row['opcode'] for row in report}
core += f'''
void faux_portable_prepare(Instruction *code, u32 count) {{
    for (u32 index=0; index<count; ++index) {{
        Instruction *ins=code+index;
        ins->handler=(void *)handlers[ins->opcode];
        if(ins->opcode=={indices['LibraryTailSameMetered']}) ins->imm=(u64)(code+ins->imm);
    }}
}}
'''
core += '''
unsigned faux_portable_read_element(const u64 *words, const u64 *stamps, u64 count,
    u64 row, u64 epoch, u64 expected_epoch, u64 expected_stamp, u64 *word) {
    if (row>=count || ((epoch^expected_epoch)|(stamps[row]^expected_stamp))) return 0;
    *word=words[row];
    return 1;
}
void faux_portable_write_element(u64 *words, u64 row, u64 word) { words[row]=word; }
'''
if region_v2:
    core += (Path(__file__).parent / 'resource_region.c.in').read_text(encoding='utf-8')
(output / 'portable.c').write_text(core, encoding='utf-8')
arms = '\n'.join(f'    "{row["name"]}" => Some({row["opcode"]}),' for row in report)
sequences = '\n'.join('    (&[' + ', '.join(str(indices[name]) for name in sequence) + '], '
                      + str(indices[sequence_name(sequence)]) + '),'
                      for sequence in sorted(LIBRARY_SEQUENCES, key=len, reverse=True))
loops = []
for name, body in LIBRARY_LOOPS.items():
    slots = {}
    rows = []
    for op, operands in (*body, ('Less', 'test index limit')):
        offsets = [slots.setdefault(slot, len(slots)) for slot in operands.split()]
        rows.append(f'({indices[op]}, &{offsets})')
    array = f'Some({slots["array"]})' if 'array' in slots else 'None'
    loops.append(f'    ({indices[name]}, &[{", ".join(rows)}], {len(slots)}, {array}),')
(output / 'opcodes.rs').write_text('fn opcode(name: &str) -> Option<u32> { match name {\n' + arms + '\n    _ => None,\n} }\n'
    + 'const SEQUENCES: &[(&[u32], u32)] = &[\n' + sequences + '\n];\n'
    + f'const WORD_LEAF: [u32; {len(LIBRARY_WORD_LEAF)}] = '
    + str([indices[sequence_name(LIBRARY_WORD_LEAF)], *[indices[op] for op in LIBRARY_WORD_LEAF[1:]]]) + ';\n'
    + 'type LoopPattern = (u32, &\'static [(u32, &\'static [usize])], usize, Option<usize>);\n'
    + 'const LOOPS: &[LoopPattern] = &[\n' + '\n'.join(loops) + '\n];\n', encoding='utf-8')
