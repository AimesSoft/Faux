//! 后台完成降级、优化和直接边联接。只在传递时拆掉单线程引用。
//! 寄存器窗口、恢复表、标识表、调用映射和配置都按所有权转移。
use super::{Code, Function, Rc};

/// 只能从已生成的代码取得。内容不会经过外部文件或宿主输入。
pub struct PreparedCode(Box<dyn FnOnce() -> Result<Code, String> + Send>);

impl PreparedCode {
    /// 在实例所在的线程还原本地共享值。
    pub fn finish(self) -> Result<Code, String> {
        (self.0)()
    }
}

impl Function {
    fn transfer(self) -> Result<impl FnOnce() -> Result<Self, String> + Send, String> {
        let Self {
            result,
            lower,
            name,
            owner,
            params,
            names,
            types,
            registers,
            sites,
            labels,
            ops,
            direct,
            resume_slots,
            resume_points,
            suspendable,
            optimized,
            resume,
        } = self;
        let registers = Rc::unwrap_or_clone(registers);
        // 只有解释指令中可含 Rc 常量和形状。沿用缓存的指令表示，在内存中转交值，
        // 保留 u64、浮点数和嵌套结构，不对原生入口编码或解码空指令。
        let instructions = (!ops.is_empty())
            .then(|| serde_json::to_value(ops))
            .transpose()
            .map_err(|e| format!("无法转移 {name} 的解释指令：{e}"))?;
        Ok(move || {
            let ops = match instructions {
                Some(data) => serde_json::from_value(data)
                    .map_err(|e| format!("无法恢复 {name} 的解释指令：{e}"))?,
                None => vec![],
            };
            Ok(Self {
                result,
                lower,
                name,
                owner,
                params,
                names,
                types,
                registers: Rc::new(registers),
                sites,
                labels,
                ops,
                direct,
                resume_slots,
                resume_points,
                suspendable,
                optimized,
                resume,
            })
        })
    }
}

impl Code {
    /// 让准备线程交出已完成的指令和原生参数窗口。运行期间仍使用单线程的寄存器和常量。
    pub fn into_prepared(self) -> Result<PreparedCode, String> {
        let Self {
            leaf_cache,
            direct_calls,
            base_ids,
            fixed,
            cfg,
            funcs,
            schemas,
            root,
            before,
            version,
            #[cfg(feature = "portable")]
            portable_enabled,
            #[cfg(feature = "portable")]
            whole,
        } = self;
        let functions = funcs
            .into_iter()
            .map(Function::transfer)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(PreparedCode(Box::new(move || {
            let funcs = functions
                .into_iter()
                .map(|finish| finish())
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Self {
                leaf_cache,
                direct_calls,
                base_ids,
                fixed,
                cfg,
                funcs,
                schemas,
                root,
                before,
                version,
                #[cfg(feature = "portable")]
                portable_enabled,
                #[cfg(feature = "portable")]
                whole,
            })
        })))
    }
}

#[test]
fn optimized_and_canonical_windows_cross_threads_without_changing_code() {
    use crate::{Budget, Passes, compile_beside};
    use std::collections::BTreeSet;
    let program = include_str!("../../../exec/samples/default.exec")
        .parse::<faux_exec::ir::Program>()
        .unwrap();
    for native in [
        BTreeSet::new(),
        BTreeSet::from(["echo".to_string()]),
        program.regions.keys().cloned().collect(),
    ] {
        for budget in [
            Budget::default(),
            Budget {
                function: 0,
                session: 0,
            },
        ] {
            let build = || {
                compile_beside(&program, Passes::ALL, budget, &native)
                    .unwrap()
                    .0
            };
            let prepared = std::thread::scope(|scope| {
                scope
                    .spawn(|| build().into_prepared())
                    .join()
                    .unwrap()
                    .unwrap()
            });
            let code = prepared.finish().unwrap();
            assert!(code == build());
            assert!(
                code.bytecode_entries()
                    .all(|(name, _)| !native.contains(name))
            );
            assert_eq!(
                code.bytecode_entries().count(),
                program.regions.len() - native.len()
            );
        }
    }
}
