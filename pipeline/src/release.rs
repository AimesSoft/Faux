//! 可再次编程的发布物。保留未织入的类型图和结构化语法，无需项目文件或源码。
//! 新旧模块合并检查，检查通过才构造不可变候选。装载不依赖活实例。
use crate::{
    ExecutionLimits, Loaded, Script,
    evolution::{Error, Instance, Revision},
    link::{Check, key, link_modules},
    load_program,
    resume::digest,
};
use faux::{
    SourceFile, ast,
    core::{Artifact, Id, Node, Op, Patch},
    lexer::Pos,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod fields;
mod inline;
mod query;
mod revision;
mod syntax;
pub use fields::Observation;
use revision::{BodyEdit, Introductions};

type Syntax = (String, ast::File);
const FORMAT: &str = "faux.release.1";
const LANGUAGE: &str = "faux.core.1";

#[derive(Clone)]
pub struct Release {
    archive: Archive,
    order: Vec<Id>,
    dispatch: Vec<faux::core::Dispatch>,
    version: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    format: String,
    language: String,
    hosts: usize,
    files: Vec<Syntax>,
    modules: Vec<Artifact>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    introductions: Introductions,
}

/// 精确绑定基础发布物的变更。可跨实例保存和传递，不包含运行状态。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    base: String,
    edits: Value,
}

impl Change {
    pub fn base(&self) -> &str {
        &self.base
    }
    pub fn edits(&self) -> &Value {
        &self.edits
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Edit {
    Revise(BodyEdit),
    Add {
        add: String,
        path: Option<String>,
    },
    Module {
        module: Box<ast::File>,
        path: Option<String>,
    },
    Remove {
        remove: String,
    },
    Patch {
        patch: String,
        target: String,
        key: Option<String>,
        op: String,
        value: Value,
    },
}

fn parsed(sources: &[SourceFile]) -> Check<Vec<Syntax>> {
    faux::parse_sources(sources).map_err(|errors| errors.join("\n"))
}

fn qualified(name: &str) -> Check<Id> {
    let (pkg, name) = name.split_once("::").ok_or("名称应为模块::声明")?;
    if pkg.is_empty() || name.is_empty() || name.contains("::") {
        return Err("名称应为模块::声明".into());
    }
    Ok(Id::named(pkg.into(), name.into()))
}

fn literal(value: Value) -> Check<ast::ExprKind> {
    use ast::ExprKind::*;
    Ok(match value {
        Value::Bool(v) => Bool(v),
        Value::String(v) => Str(v),
        Value::Number(v) if v.is_u64() || v.is_i64() => Int(v.to_string()),
        Value::Number(v) => Decimal(v.to_string()),
        Value::Null => None,
        _ => return Err("需要标量值".into()),
    })
}

impl Release {
    pub fn compile(sources: &[SourceFile]) -> Check<Self> {
        let hosts = sources.iter().take_while(|s| !s.is_mod).count();
        if hosts == 0 || sources[hosts..].iter().any(|s| !s.is_mod) {
            return Err("先给出基础模块，再按顺序给出扩展".into());
        }
        Self::from_syntax(parsed(sources)?, hosts)
    }

    /// 结构化构造绕过文本解析器，名称解析、捕获和类型检查路径相同。
    pub fn from_syntax(files: Vec<Syntax>, hosts: usize) -> Check<Self> {
        Self::checked(files, hosts, Introductions::new())
    }

    fn checked(files: Vec<Syntax>, hosts: usize, introductions: Introductions) -> Check<Self> {
        if files.iter().any(|(_, f)| {
            f.implicit || f.module.is_empty() || f.uses.iter().any(|u| u.path.is_empty())
        }) {
            return Err("发布物需要具名的显式模块".into());
        }
        for (path, file) in &files {
            syntax::validate(file).map_err(|why| format!("{path}: {why}"))?;
        }
        revision::validate(&files, &introductions)?;
        let modules = faux::emit_syntax(files.clone()).map_err(|errors| errors.join("\n"))?;
        if files.len() != modules.len() {
            return Err("模块与语法图不对应".into());
        }
        let linked = link_modules(modules.clone(), hosts, None)?;
        let order = linked.patches.into_iter().map(|p| p.id).collect();
        let archive = Archive {
            format: FORMAT.into(),
            language: LANGUAGE.into(),
            hosts,
            files,
            modules,
            introductions,
        };
        let version = digest(&serde_json::to_vec(&archive).map_err(|e| e.to_string())?);
        Ok(Self {
            archive,
            order,
            dispatch: linked.dispatch,
            version,
        })
    }

    pub fn encode(&self) -> Check<String> {
        serde_json::to_string(&self.archive).map_err(|e| e.to_string())
    }

    pub fn decode(text: &str) -> Check<Self> {
        let archive: Archive = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if archive.format != FORMAT || archive.language != LANGUAGE {
            return Err("发布格式或语言版本不匹配".into());
        }
        let result = Self::checked(archive.files, archive.hosts, archive.introductions)?;
        if result.modules() != archive.modules {
            return Err("发布物的类型图与语法和绑定不一致".into());
        }
        Ok(result)
    }

    pub fn version(&self) -> &str {
        &self.version
    }
    pub fn modules(&self) -> &[Artifact] {
        &self.archive.modules
    }
    pub fn syntax(&self) -> &[Syntax] {
        &self.archive.files
    }
    pub fn hosts(&self) -> usize {
        self.archive.hosts
    }

    pub fn load(&self, script: &Script) -> Check<Loaded> {
        self.load_program(script.into())
    }

    pub fn load_program(&self, limits: ExecutionLimits) -> Check<Loaded> {
        load_program(
            self.modules().to_vec(),
            self.hosts(),
            limits,
            None,
            &Default::default(),
        )
    }

    /// 创建独立的参考执行实例。应用选择要调用的函数以及下一次工作的时机。
    pub fn instantiate(&self) -> Result<Instance<'static>, Error> {
        let revision = Revision::from_modules(self.modules().to_vec(), self.hosts())?;
        Instance::new(&revision)
    }

    pub fn append(&self, sources: &[SourceFile]) -> Check<Self> {
        if sources.is_empty() || sources.iter().any(|s| !s.is_mod) {
            return Err("需要新增扩展模块".into());
        }
        self.compose(BTreeSet::new(), parsed(sources)?, vec![])
    }

    pub fn remove(&self, modules: &[&str]) -> Check<Self> {
        let names = modules
            .iter()
            .map(|s| s.to_string())
            .collect::<BTreeSet<_>>();
        if names.len() != modules.len() {
            return Err("撤销目标重复".into());
        }
        self.compose(names, Vec::new(), vec![])
    }

    pub fn change(&self, edits: &Value) -> Check<Change> {
        self.preview(edits).map(|(change, _)| change)
    }

    /// 同一次派生返回可保存的变更和只读候选，便于工具继续查询。
    pub fn preview(&self, edits: &Value) -> Check<(Change, Self)> {
        let next = self.edit(edits)?;
        let change = Change {
            base: self.version.clone(),
            edits: edits.clone(),
        };
        Ok((change, next))
    }

    pub fn derive(&self, change: &Change) -> Check<Self> {
        if change.base != self.version {
            return Err("变更预期的基础版本不符".into());
        }
        self.edit(&change.edits)
    }

    /// 同批编辑先组合，最后一次性解析依赖和检查结果。
    pub fn edit(&self, edits: &Value) -> Check<Self> {
        let edits: Vec<Edit> =
            serde_json::from_value(edits.clone()).map_err(|e| format!("变更格式错误：{e}"))?;
        let mut added = Vec::<Syntax>::new();
        let mut generated = BTreeMap::<String, usize>::new();
        let mut removed = BTreeSet::new();
        let mut revisions = Vec::new();
        let mut anchors = Vec::new();
        for edit in edits {
            match edit {
                Edit::Revise(edit) => revisions.push(edit),
                Edit::Add { add, path } => {
                    let path =
                        path.unwrap_or_else(|| format!("change/{}.fx", digest(add.as_bytes())));
                    added.extend(parsed(&[SourceFile {
                        text: add,
                        path,
                        is_mod: true,
                    }])?);
                }
                Edit::Module { module, path } => {
                    added.push((
                        path.unwrap_or_else(|| format!("{}.fx", module.module.join("."))),
                        *module,
                    ));
                }
                Edit::Remove { remove } => {
                    if !removed.insert(remove.clone()) {
                        return Err(format!("撤销目标重复：{remove}"));
                    }
                }
                Edit::Patch {
                    patch,
                    target,
                    key,
                    op,
                    value,
                } => {
                    let id = qualified(&patch)?;
                    let target = self
                        .modules()
                        .iter()
                        .flat_map(|module| {
                            module
                                .decls
                                .iter()
                                .map(|d| &d.id)
                                .chain(module.patches.iter().map(|p| &p.id))
                        })
                        .find(|id| crate::link::key(id) == target)
                        .ok_or_else(|| format!("不存在的目标：{target}"))?
                        .clone();
                    let anchor = key.unwrap_or_else(|| "$entry".into());
                    let prior = generated.get(&id.pkg).copied();
                    let offset = prior.map_or(0, |index| added[index].1.nodes);
                    let mut file = self.patch_module(&id, &target, &anchor, &op, value, offset)?;
                    if let Some(index) = prior {
                        let module = &mut added[index].1;
                        module.decls.append(&mut file.1.decls);
                        module.nodes = file.1.nodes;
                    } else {
                        generated.insert(id.pkg.clone(), added.len());
                        added.push(file);
                    }
                    anchors.push((id, target, anchor));
                }
            }
        }
        let result = self.compose(removed, added, revisions)?;
        // 选择器只是编译手段，必须精确命中预期定义和调用阶段。
        for (id, target, anchor) in anchors {
            if !result
                .patches()
                .any(|p| p.id == id && p.target.decl == target && p.target.key == anchor)
            {
                return Err(format!("未命中预期目标：{} @ {anchor}", key(&target)));
            }
        }
        Ok(result)
    }

    fn compose(
        &self,
        removed: BTreeSet<String>,
        added: Vec<Syntax>,
        revisions: Vec<BodyEdit>,
    ) -> Check<Self> {
        if added.is_empty() && removed.is_empty() && revisions.is_empty() {
            return Err("缺少变更".into());
        }
        for pkg in &removed {
            if !self.modules()[self.hosts()..].iter().any(|a| &a.pkg == pkg) {
                return Err(format!("撤销目标不存在或是基础模块：{pkg}"));
            }
        }
        let mut files = Vec::new();
        for (module, file) in self.modules().iter().zip(self.syntax()) {
            if removed.contains(&module.pkg) {
                continue;
            }
            // 即便同批提供同名新模块，也不自动把遗留依赖重绑给它。
            if let Some(dependency) = module
                .imports
                .iter()
                .find(|i| removed.contains(&i.target.pkg))
            {
                return Err(format!("{} 仍依赖 {}", module.pkg, key(&dependency.target)));
            }
            files.push(file.clone());
        }
        let (introductions, targets) = self.revise(&mut files, &removed, revisions)?;
        files.extend(added);
        let result = Self::checked(files, self.hosts(), introductions)?;
        self.check_targets(&result, &removed, &targets)?;
        if self.version == result.version {
            return Err("重复变更".into());
        }
        Ok(result)
    }

    fn patches(&self) -> impl Iterator<Item = &Patch> {
        self.modules().iter().flat_map(|a| &a.patches)
    }

    fn patch_module(
        &self,
        id: &Id,
        target: &Id,
        anchor: &str,
        op: &str,
        value: Value,
        offset: u32,
    ) -> Check<Syntax> {
        use ast::{
            Advice, BinOp, Block, Decl, DeclKind, Expr, ExprKind, NodeId, Site, Stmt, StmtKind,
        };
        let name = key(target);
        let (site, arity) = if anchor == "$entry" {
            let decl = self
                .modules()
                .iter()
                .flat_map(|m| &m.decls)
                .find(|d| &d.id == target)
                .ok_or_else(|| format!("不存在的声明：{name}"))?;
            (Site::Boundary, decl.api.params.len())
        } else {
            let nodes = self.nodes(target);
            let node = nodes
                .iter()
                .find(|n| n.key == anchor)
                .ok_or_else(|| format!("不存在的锚点：{name} @ {anchor}"))?;
            let arity = if let Op::Apply { plan } = &node.op {
                plan.slots.len()
            } else {
                0
            };
            let (label, whole) = anchor
                .strip_suffix("$expr")
                .map_or((anchor, false), |s| (s, true));
            let site = if node.named {
                Site::Anchor {
                    name: label.into(),
                    whole,
                }
            } else {
                let index = label
                    .strip_prefix('e')
                    .and_then(|s| s.split('$').next()?.parse().ok())
                    .ok_or("该锚点不是独立值表达式")?;
                Site::Node {
                    id: NodeId(index),
                    whole,
                }
            };
            (site, arity)
        };
        let nodes = u32::try_from(arity)
            .ok()
            .and_then(|len| offset.checked_add(6)?.checked_add(len))
            .ok_or("变更节点过多")?;
        let pos = Pos {
            line: offset + 1,
            col: 1,
        };
        let value = Expr {
            id: NodeId(offset + 1),
            pos,
            kind: literal(value)?,
        };
        let body = |e: Expr| Block {
            id: NodeId(offset + 2),
            pos,
            stmts: vec![Stmt {
                id: NodeId(offset + 3),
                pos,
                label: None,
                kind: StmtKind::Expr(e),
            }],
        };
        let binder = |i: usize| ast::Binder {
            id: NodeId(offset + i as u32 + 6),
            name: format!("arg{i}"),
        };
        let advice = match op {
            "replace" => Advice::Replace {
                params: (0..arity).map(binder).collect(),
                body: body(value),
            },
            "add" | "scale" => Advice::Map {
                result: binder(0),
                body: body(Expr {
                    id: NodeId(offset + 4),
                    pos,
                    kind: ExprKind::Binary {
                        op: if op == "add" { BinOp::Add } else { BinOp::Mul },
                        left: Box::new(Expr {
                            id: NodeId(offset + 5),
                            pos,
                            kind: ExprKind::Name(binder(0).name),
                        }),
                        right: Box::new(value),
                    },
                }),
            },
            "atLeast" | "atMost" => Advice::Adjust {
                op: if op == "atLeast" {
                    ast::Adjust::AtLeast
                } else {
                    ast::Adjust::AtMost
                },
                amount: value,
            },
            _ => return Err(format!("未知操作：{op}")),
        };
        let mut path = target.pkg.split('.').map(str::to_owned).collect::<Vec<_>>();
        let parent = target.name.split('@').next().unwrap();
        path.extend(parent.split('.').map(str::to_owned));
        let patch = ast::Patch {
            name: id.name.clone(),
            target: path,
            site,
            when: None,
            order: vec![],
            advice: vec![advice],
        };
        let file = ast::File {
            module: id.pkg.split('.').map(str::to_owned).collect(),
            implicit: false,
            domain: "sim".into(),
            uses: vec![],
            forms: vec![],
            applications: vec![],
            nodes,
            state_args: Default::default(),
            decls: vec![Decl {
                pos,
                was: None,
                external: false,
                kind: DeclKind::Patch(patch),
            }],
        };
        Ok((format!("{}.fx", id.pkg), file))
    }

    fn nodes(&self, id: &Id) -> Vec<&Node> {
        self.modules()
            .iter()
            .flat_map(|m| &m.decls)
            .filter(|d| &d.id == id)
            .flat_map(|d| {
                d.default_nodes
                    .iter()
                    .chain(d.body.iter().flat_map(|b| &b.nodes))
            })
            .chain(
                self.patches()
                    .filter(|p| &p.id == id)
                    .flat_map(|p| p.body.iter().flat_map(|b| &b.nodes)),
            )
            .collect()
    }
}
