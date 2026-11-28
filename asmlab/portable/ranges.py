"""对单回边、无调用的整数循环做带入口守卫的区间归纳。"""
I32 = (-(1 << 31), (1 << 31) - 1)


def prove(sequence):
    if not sequence or sequence[-1][0] != 'Step':
        return [], {}
    index, bound, (_, step, test, _, _) = sequence[-1][1]
    protected = {index, bound, step, test}
    if len(protected) != 4 or any(kind not in {'Field', 'Index', 'Read', 'Write', 'Add', 'Int', 'MulImm', 'RemImm'} or
                                  (kind != 'Write' and args[0] in protected) for kind, args in sequence[:-1]):
        return [], {}
    fields = sorted({args[1][1] for kind, args in sequence if kind == 'Field'})
    divisors = sorted({args[2][1] for kind, args in sequence if kind == 'RemImm' and 0 < args[2][1] <= I32[1]})
    indexed = any(kind == 'Index' for kind, _ in sequence)
    guards = [f'cell{step}==1', f'(i32)cell{index}>=0', f'(i32)cell{index}<(i32)cell{bound}']
    if indexed:
        guards.append(f'cell{bound}<=ctx->length')
    candidate = divisors[0] if fields and divisors and not indexed else None
    invariant = (1-candidate, candidate-1) if candidate else I32
    state = {index: (0, candidate-1 if candidate else I32[1]-1)}
    memory = dict.fromkeys(fields, invariant)
    if candidate:
        guards += [f'cell{bound}<={candidate}', f'ctx->length>{max(fields)}']
        for field in fields:
            guards += [f'(i64)block[{field}]>={invariant[0]}', f'(i64)block[{field}]<={invariant[1]}']
    pointers = {}; hits = {}
    for phase, (kind, args) in enumerate(sequence[:-1]):
        dest, left, *rest = args
        lhs = state.get(left, I32); rhs = state.get(rest[0], I32) if rest else I32
        location = pointers.get(left); target = pointers.get(dest)
        if kind != 'Write':
            state.pop(dest, None); pointers.pop(dest, None)
        if kind == 'Field': pointers[dest] = left[1]
        elif kind == 'Index' and left == index: hits[phase] = kind
        elif kind == 'Read': state[dest] = memory.get(location, I32)
        elif kind == 'Write':
            if target is None: memory = dict.fromkeys(fields, I32)
            else: memory[target] = lhs
        elif kind == 'Int': state[dest] = (left[1], left[1])
        elif kind in ('Add', 'MulImm'):
            if kind == 'Add':
                result = (lhs[0]+rhs[0], lhs[1]+rhs[1])
            else: result = sorted(value*rest[0][1] for value in lhs)
            if I32[0] <= result[0] <= result[1] <= I32[1]:
                hits[phase] = kind; state[dest] = result
        elif kind == 'RemImm':
            divisor = rest[0][1]
            if divisor > 0:
                state[dest] = (1-divisor, divisor-1)
                if -2*divisor < lhs[0] and lhs[1] < 2*divisor: hits[phase] = kind
    if candidate and any(not (invariant[0] <= low <= high <= invariant[1]) for low, high in memory.values()):
        return [], {}
    hits[len(sequence)-1] = 'Step'
    return guards, hits
