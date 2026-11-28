"""按经过验证的控制流选择可融合的直线段。"""

STRAIGHT = {'Int', 'Copy', 'Equal', 'Less', 'Add', 'Add64', 'Index', 'Field', 'Read', 'Write'}
JUMPS = {'Back', 'Branch', 'Jump', 'Call', 'Next'}
FINAL = JUMPS | {'Return'}


OPERANDS = ('dst', 'left', 'right', 'bits', 'sign', 'flags', 'imm')


def select(image, names, typed, fixed=False):
    code = image['code']
    entries = {image['entry']}
    for ins in code:
        op = names[ins['opcode']]
        if op in JUMPS:
            entries.add(ins['imm'])
        if op == 'Branch':
            entries.add(ins['right'])

    pos = 0
    while pos < len(code):
        seq = []
        start = pos
        while pos < len(code) and len(seq) < 24 and (pos == start or pos not in entries):
            name = names[code[pos]['opcode']]
            if name not in STRAIGHT and name not in typed and name not in FINAL:
                break
            seq.append((name, tuple(code[pos].get(field, 0) for field in OPERANDS)) if fixed else name)
            pos += 1
            if name in FINAL:
                break
        if len(seq) > 1:
            yield start, tuple(seq)
        if pos == start:
            pos += 1
