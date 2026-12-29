#[cfg(faux_structured_only)]
#[test]
fn source_ranges_require_the_text_frontend() {
    assert!(!faux::HAS_SOURCE_FRONTEND);
    let message = faux::parse_with_ranges("module a: sim").unwrap_err();
    assert!(message.contains("没有文本前端"));
    assert_eq!(message, faux::token_ranges("a").unwrap_err());
}

#[cfg(not(faux_structured_only))]
mod text {
    use faux::ast::*;

    fn parse(source: &str) -> (File, faux::SourceRanges) {
        assert!(faux::HAS_SOURCE_FRONTEND);
        let (file, ranges) = faux::parse_with_ranges(source).unwrap();
        let plain = faux::parser::parse(faux::lexer::lex(source).unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(plain).unwrap(),
            serde_json::to_value(&file).unwrap()
        );
        assert_eq!(file.decls.len(), ranges.decls.len());
        assert_eq!(file.applications.len(), ranges.applications.len());
        assert_eq!(file.forms.len(), ranges.forms.len());
        assert_eq!(file.uses.len(), ranges.uses.len());
        assert_eq!(ranges.nodes.len(), file.nodes as usize);
        for i in 1..=file.nodes {
            assert!(source.get(ranges.nodes[&NodeId(i)].clone()).is_some());
        }
        (file, ranges)
    }

    #[test]
    fn impl_methods_parentheses_and_nested_type_arguments() {
        let source = concat!(
            "module sample : sim // 分数\r\n",
            "interface Score { fn score(self) → i32 }\r\n",
            "struct Box { x:i32 = (2) }\r\n",
            "impl Score for Box as Rates {\r\n",
            "\tfn score(self:Box) → i32 { (self.x + (2)) * 3 } // 实现\r\n",
            "}\r\n",
            "fn run(tab:Map<i32,Map<i32,Box>>) → i32 { tab[1][2].x }\r\n",
        );
        let (file, ranges) = parse(source);
        let node = |id: NodeId| &source[ranges.nodes[&id].clone()];
        assert_eq!(file.decls.len(), 5);
        let DeclKind::Interface { methods, .. } = &file.decls[0].kind else {
            panic!()
        };
        assert_eq!(&source[ranges.members[&0][0].clone()], "fn score(self) → i32");
        let param = &methods[0].params[0];
        assert_eq!(node(param.binder.id), "self");
        let Type::Named { id, .. } = &param.ty else { panic!() };
        let end = ranges.nodes[&param.binder.id].end;
        assert_eq!(ranges.nodes[id], end..end);

        let DeclKind::Record { fields, .. } = &file.decls[1].kind else {
            panic!()
        };
        assert_eq!(&source[ranges.members[&1][0].clone()], "x:i32 = (2)");
        let default = fields[0].default.as_ref().unwrap();
        let first_two = source.find("(2)").unwrap() + 1;
        assert_eq!(ranges.nodes[&default.id], first_two..first_two + 1);

        assert!(matches!(file.decls[2].kind, DeclKind::Impl { .. }));
        assert_eq!(
            &source[ranges.decls[2].clone()],
            "impl Score for Box as Rates {\r\n\tfn score(self:Box) → i32 { (self.x + (2)) * 3 } // 实现\r\n}"
        );
        let DeclKind::Routine(method) = &file.decls[3].kind else {
            panic!()
        };
        assert_eq!(
            &source[ranges.decls[3].clone()],
            "fn score(self:Box) → i32 { (self.x + (2)) * 3 }"
        );
        let receiver = method.params[0].binder.id;
        assert_eq!(node(receiver), "self");
        assert_eq!(&source[ranges.params[&receiver].clone()], "self:Box");
        let body = method.body.as_ref().unwrap();
        assert_eq!(node(body.id), "{ (self.x + (2)) * 3 }");
        let StmtKind::Expr(product) = &body.stmts[0].kind else {
            panic!()
        };
        assert_eq!(node(product.id), "(self.x + (2)) * 3");
        let ExprKind::Binary { left: sum, .. } = &product.kind else {
            panic!()
        };
        assert_eq!(node(sum.id), "self.x + (2)");
        let ExprKind::Binary { left, right, .. } = &sum.kind else {
            panic!()
        };
        assert_eq!(node(left.id), "self.x");
        let second_two = source.rfind("(2)").unwrap() + 1;
        assert_eq!(ranges.nodes[&right.id], second_two..second_two + 1);

        let DeclKind::Routine(run) = &file.decls[4].kind else {
            panic!()
        };
        assert_eq!(
            &source[ranges.decls[4].clone()],
            "fn run(tab:Map<i32,Map<i32,Box>>) → i32 { tab[1][2].x }"
        );
        let Type::Named { id: outer, args, .. } = &run.params[0].ty else {
            panic!()
        };
        let Type::Named { id: inner, .. } = &args[1] else {
            panic!()
        };
        assert_eq!(node(*outer), "Map<i32,Map<i32,Box>>");
        assert_eq!(node(*inner), "Map<i32,Box>");
        let StmtKind::Expr(field) = &run.body.as_ref().unwrap().stmts[0].kind else {
            panic!()
        };
        let ExprKind::Field { base, .. } = &field.kind else {
            panic!()
        };
        let ExprKind::Index { base: first, .. } = &base.kind else {
            panic!()
        };
        assert_eq!(node(field.id), "tab[1][2].x");
        assert_eq!(node(base.id), "tab[1][2]");
        assert_eq!(node(first.id), "tab[1]");
    }

    #[test]
    fn patch_alias_selector_and_labeled_advice_call() {
        let source = concat!(
            "module audit : sim\n",
            "🩹 change on service.work at call weigh[1] {\n",
            "    around(n) { #spot next((n + 2)) } // 通知\n",
            "}\n",
        );
        let (file, ranges) = parse(source);
        let node = |id: NodeId| &source[ranges.nodes[&id].clone()];
        let DeclKind::Patch(patch) = &file.decls[0].kind else {
            panic!()
        };
        assert_eq!(ranges.decls[0], source.find('🩹').unwrap()..source.len() - 1);
        let name_end = source.find(" on ").unwrap();
        assert_eq!(ranges.patch_conditions[&0], name_end..name_end);
        assert_eq!(&source[ranges.patch_targets[&0].clone()], "service.work");
        assert_eq!(&source[ranges.patch_sites[&0].clone()], "at call weigh[1]");
        assert_eq!(
            &source[ranges.advice[&0][0].clone()],
            "around(n) { #spot next((n + 2)) }"
        );
        let Advice::Around { params, body, .. } = &patch.advice[0] else {
            panic!()
        };
        let binder = source.find("(n)").unwrap() + 1;
        assert_eq!(ranges.nodes[&params[0].id], binder..binder + 1);
        assert_eq!(node(body.id), "{ #spot next((n + 2)) }");
        let stmt = &body.stmts[0];
        let StmtKind::Expr(labeled) = &stmt.kind else { panic!() };
        let ExprKind::Labeled { inner, .. } = &labeled.kind else {
            panic!()
        };
        let ExprKind::Call { callee, args, .. } = &inner.kind else {
            panic!()
        };
        assert_eq!(node(stmt.id), "#spot next((n + 2))");
        assert_eq!(node(labeled.id), "#spot next((n + 2))");
        assert_eq!(node(inner.id), "next((n + 2))");
        assert_eq!(node(callee.id), "next");
        let arg = &args[0].value;
        assert_eq!(node(arg.id), "n + 2");
        let ExprKind::Binary { left, right, .. } = &arg.kind else {
            panic!()
        };
        let reference = source.find("n + 2").unwrap();
        assert_eq!(ranges.nodes[&left.id], reference..reference + 1);
        assert_eq!(node(right.id), "2");
    }

    #[test]
    fn edits_preserve_crlf_indentation_comments_and_aliases() {
        let source = concat!(
            "// 入口\r\nmodule 规则 : sim\r\n",
            "fn 求值(x: i32 = 1) → i32 {\r\n",
            "\t#原值: let 数 = x * ( // 单位\r\n",
            "\t\t2  // 不要动这里\r\n",
            "\t) ;  // 算完了\r\n",
            "\t数\r\n",
            "}  // 尾声\r\n",
        );
        let (file, ranges) = parse(source);
        let DeclKind::Routine(routine) = &file.decls[0].kind else {
            panic!()
        };
        let param = &routine.params[0];
        assert_eq!(&source[ranges.params[&param.binder.id].clone()], "x: i32 = 1");
        let stmt = &routine.body.as_ref().unwrap().stmts[0];
        assert_eq!(
            &source[ranges.nodes[&stmt.id].clone()],
            "#原值: let 数 = x * ( // 单位\r\n\t\t2  // 不要动这里\r\n\t)"
        );
        let StmtKind::Let { value: Some(expr), .. } = &stmt.kind else {
            panic!()
        };
        let ExprKind::Binary { right, .. } = &expr.kind else {
            panic!()
        };
        let mut edited = source.to_owned();
        edited.replace_range(ranges.nodes[&right.id].clone(), "40");
        assert_eq!(edited, source.replace("\t2  ", "\t40  "));
        let (_, reparsed) = parse(&edited);
        assert_eq!(&edited[reparsed.nodes[&right.id].clone()], "40");
        let (_, shifted) = parse(&format!("// 新版\r\n{edited}"));
        assert_ne!(reparsed.nodes[&right.id], shifted.nodes[&right.id]);
    }

    #[test]
    fn source_tokens_keep_original_spelling_and_escapes() {
        let source = "  🩹 中文 // 注释\r\n→ (vrai,\n faux, ???, …, ∅, \"a\\n中\\\"\" ) \t\n";
        let words: Vec<_> = faux::token_ranges(source)
            .unwrap()
            .into_iter()
            .map(|span| &source[span])
            .collect();
        assert_eq!(
            words,
            [
                "🩹",
                "中文",
                "\n",
                "→",
                "(",
                "vrai",
                ",",
                "faux",
                ",",
                "???",
                ",",
                "…",
                ",",
                "∅",
                ",",
                "\"a\\n中\\\"\"",
                ")",
                "\n"
            ]
        );
        assert!(faux::token_ranges("// 只有注释\r\n").unwrap().is_empty());
        assert!(
            faux::parse_with_ranges("module 中文 : sim\r\nfn 读(")
                .unwrap_err()
                .starts_with("2:6:")
        );
        assert!(faux::token_ranges("变量 $").unwrap_err().starts_with("1:4:"));
    }

    #[test]
    fn applications_extensions_patch_clauses_and_initializers() {
        let source = concat!(
            "module audit : sim\n",
            "use app.rules.{one, two} // imported\n",
            "use core.*;\n",
            "form rule for app.registry { value: cost }\n",
            "var table:Map<i32,i32> = default // table\n",
            "rule small(x:i32) → i32 value 2 { x }\n",
            "private const cost:i32 = (5)\n",
            "enum Color { Red, Green }\n",
            "extend Color { Blue(alpha:i32) else Color.Red }\n",
            "patch change when vrai on app.Color.#member.Blue { order before other, add 2, scale (4) }\n",
        );
        let (_, ranges) = parse(source);
        let get = |span: &std::ops::Range<usize>| &source[span.clone()];
        assert_eq!(get(&ranges.uses[0]), "use app.rules.{one, two}");
        assert_eq!(get(&ranges.uses[1]), "use core.*");
        assert_eq!(get(&ranges.forms[0]), "form rule for app.registry { value: cost }");
        assert_eq!(get(&ranges.applications[0]), "rule small(x:i32) → i32 value 2 { x }");
        assert_eq!(get(&ranges.initializers[&0]), "default");
        assert_eq!(get(&ranges.initializers[&1]), "(5)");
        assert_eq!(get(&ranges.decls[1]), "private const cost:i32 = (5)");
        assert_eq!(get(&ranges.members[&2][1]), "Green");
        assert_eq!(get(&ranges.members[&3][0]), "Blue(alpha:i32) else Color.Red");
        assert_eq!(get(&ranges.patch_conditions[&4]), "when vrai");
        assert_eq!(get(&ranges.patch_targets[&4]), "app.Color.#member.Blue");
        let end = ranges.patch_targets[&4].end;
        assert_eq!(ranges.patch_sites[&4], end..end);
        assert_eq!(
            ranges.advice[&4].iter().map(get).collect::<Vec<_>>(),
            ["add 2", "scale (4)"]
        );
    }

    #[test]
    fn state_arguments_and_speculative_comparisons() {
        let source = concat!(
            "module demo : sim\n",
            "fn use_state() { rate<Vec<i32>>\n   .apply(3) }\n",
            "fn test() { a<b >> 3 }",
        );
        let (file, ranges) = parse(source);
        let node = |id| &source[ranges.nodes[&id].clone()];
        assert_eq!(file.state_args.len(), 1);
        let (&id, ty) = file.state_args.iter().next().unwrap();
        assert_eq!(node(id), "rate<Vec<i32>>");
        let Type::Named { id, .. } = ty else { panic!() };
        assert_eq!(node(*id), "Vec<i32>");
        let DeclKind::Routine(first) = &file.decls[0].kind else {
            panic!()
        };
        let StmtKind::Expr(call) = &first.body.as_ref().unwrap().stmts[0].kind else {
            panic!()
        };
        assert_eq!(node(call.id), "rate<Vec<i32>>\n   .apply(3)");
        let DeclKind::Routine(second) = &file.decls[1].kind else {
            panic!()
        };
        let StmtKind::Expr(cmp) = &second.body.as_ref().unwrap().stmts[0].kind else {
            panic!()
        };
        let ExprKind::Binary { right, .. } = &cmp.kind else {
            panic!()
        };
        assert_eq!(node(right.id), "b >> 3");
    }

    #[test]
    fn failed_type_lookahead_restores_split_angles_and_nested_state_arguments() {
        // 先试读 <[类型]>，到 } 才知道右边是数组表达式。
        let source = "module demo : sim\nfn compare() { a<[f<K<T>>] }";
        let (file, ranges) = parse(source);
        let (&id, _) = file.state_args.iter().next().unwrap();
        assert_eq!(&source[ranges.nodes[&id].clone()], "f<K<T>>");
        let source = "module demo : sim\nfn compare() { a<[f<[i32;size<T>]>] }";
        let (file, ranges) = parse(source);
        let mut names: Vec<_> = file
            .state_args
            .keys()
            .map(|id| &source[ranges.nodes[id].clone()])
            .collect();
        names.sort();
        assert_eq!(names, ["f<[i32;size<T>]>", "size<T>"]);
    }
}
