use faux::ast::{DeclKind, ExprKind, Mode, Type};
use faux::lexer::{Pos, Tok, Token, lex};
use faux::{parser::parse, walk};
use std::ops::Range;

pub fn check(text: &str, seed: u64, totals: &mut [usize; 10]) {
    let Ok(tokens) = lex(text) else { return };
    let end = tokens.len() - 1;
    if end == 0 {
        return;
    }
    let mut random = super::Random(seed);
    let mut trial =
        |range: Range<usize>, replacement: Vec<Token>, kind: usize, grammatical: bool| {
            let mut edited = tokens.clone();
            edited.splice(range, replacement);
            let accepted = parse(edited).is_ok();
            if grammatical {
                assert!(accepted, "第 {kind} 类语法树编辑破坏了语法，种子 {seed}");
            }
            totals[kind] += 1;
            if kind < 4 && accepted {
                totals[9] += 1;
            }
        };
    let index = random.pick(end as u64) as usize;
    trial(index..index + 1, vec![], 0, false);
    let different: Vec<_> = (0..end)
        .filter(|other| tokens[*other].tok != tokens[index].tok)
        .collect();
    if !different.is_empty() {
        let other = different[random.pick(different.len() as u64) as usize];
        trial(index..index + 1, vec![tokens[other].clone()], 1, false);
    }
    trial(index..index, vec![tokens[index].clone()], 2, false);
    let pairs: Vec<_> = (1..end)
        .filter(|right| tokens[right - 1].tok != tokens[*right].tok)
        .collect();
    if !pairs.is_empty() {
        let right = pairs[random.pick(pairs.len() as u64) as usize];
        trial(
            right - 1..right + 1,
            vec![tokens[right].clone(), tokens[right - 1].clone()],
            3,
            false,
        );
    }
    let Ok(tree) = parse(tokens.clone()) else {
        return;
    };
    let at = |pos: Pos| {
        tokens
            .binary_search_by_key(&(pos.line, pos.col), |token| {
                (token.pos.line, token.pos.col)
            })
            .unwrap()
    };
    let mut edits: [Vec<(Range<usize>, Vec<Token>)>; 5] = Default::default();
    let token = |tok, pos| Token { tok, pos };
    let mut leaves = Vec::new();
    let mut leaf = |expr: &faux::ast::Expr| {
        if matches!(
            expr.kind,
            ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Decimal(_)
        ) {
            let index = at(expr.pos);
            let replacement = if tokens[index].tok == Tok::Int("0".into()) {
                "1"
            } else {
                "0"
            };
            leaves.push((
                index..index + 1,
                vec![token(Tok::Int(replacement.into()), expr.pos)],
            ));
        }
    };
    let mut expressions = Vec::new();
    for (index, decl) in tree.decls.iter().enumerate() {
        let start = at(decl.pos);
        let stop = tree.decls.get(index + 1).map_or(end, |next| at(next.pos));
        edits[3].push((start..stop, vec![]));
        let mut types = vec![];
        match &decl.kind {
            DeclKind::Routine(routine) => {
                if let Some(body) = &routine.body {
                    walk::block(body, &mut |_| {}, &mut |expr| expressions.push(expr));
                }
                types.extend(routine.result.iter());
                for param in &routine.params {
                    types.push(&param.ty);
                    if let Type::Named { pos, .. } = param.ty {
                        let index = at(pos);
                        let first = if param.mode == Mode::Value {
                            index
                        } else {
                            index - 1
                        };
                        let name = if param.mode == Mode::Ref {
                            "inout"
                        } else {
                            "ref"
                        };
                        edits[2].push((first..index, vec![token(Tok::Ident(name.into()), pos)]));
                    }
                }
            }
            DeclKind::Record { fields, .. } => types.extend(fields.iter().map(|field| &field.ty)),
            DeclKind::Const { value, ty, .. } => {
                types.push(ty);
                walk::expr(value, &mut |_| {}, &mut |expr| expressions.push(expr));
            }
            DeclKind::Patch(patch) => {
                let target = (start..stop)
                    .find(|index| {
                        tokens[*index].tok == Tok::Ident("on".into())
                            && tokens
                                .get(index + 1)
                                .is_some_and(|next| next.tok == Tok::Ident(patch.target[0].clone()))
                    })
                    .unwrap()
                    + 1;
                let name = format!("{}_other", patch.target[0]);
                edits[4].push((
                    target..target + 1,
                    vec![token(Tok::Ident(name), tokens[target].pos)],
                ));
            }
            _ => (),
        }
        for ty in types {
            if let Type::Named {
                pos, path, args, ..
            } = ty
            {
                if path.len() == 1 && args.is_empty() {
                    let index = at(*pos);
                    let name = if path[0] == "bool" { "i32" } else { "bool" };
                    edits[1].push((index..index + 1, vec![token(Tok::Ident(name.into()), *pos)]));
                }
            }
        }
    }
    let mut donors = Vec::new();
    for expr in &expressions {
        if let ExprKind::Binary { left, right, .. } = &expr.kind {
            if matches!(left.kind, ExprKind::Int(_) | ExprKind::Name(_))
                && matches!(right.kind, ExprKind::Int(_) | ExprKind::Name(_))
            {
                let first = at(left.pos);
                let last = at(right.pos);
                if last == first + 2 {
                    let mut fragment = vec![token(Tok::Sym("("), left.pos)];
                    fragment.extend_from_slice(&tokens[first..=last]);
                    fragment.push(token(Tok::Sym(")"), right.pos));
                    donors.push(fragment);
                }
            }
        }
    }
    for expr in expressions {
        leaf(expr);
    }
    if !donors.is_empty() {
        for (_, replacement) in &mut leaves {
            *replacement = donors[random.pick(donors.len() as u64) as usize].clone();
        }
    }
    edits[0] = leaves;
    for (kind, mut candidates) in edits.into_iter().enumerate() {
        if !candidates.is_empty() {
            let (range, replacement) =
                candidates.swap_remove(random.pick(candidates.len() as u64) as usize);
            trial(range, replacement, kind + 4, true);
        }
    }
}
