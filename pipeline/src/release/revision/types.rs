//! 已有模块中新增的结构和枚举。字段、变体以及默认值和回退的内部声明随类型一次引入，
//! 来源以这次追加为准。只看所在模块的来源，区分不了两个分支各自新增的同名类型。
use super::additions::Addition;
use super::*;
use ast::{Decl, Record};
use faux::core::{Generic, GenericKind, Ty};
use fields::Field;
use std::borrow::Cow;

/// 由本模块定义的结构和枚举。外部类型由宿主实现，写了 was 的声明要承接旧身份。组件和事件
/// 靠接口实现声明，实现也不能独立追加。
pub(super) fn plain_type(decl: &Decl) -> Option<&str> {
    if decl.external || decl.was.is_some() {
        return None;
    }
    match &decl.kind {
        DeclKind::Record {
            flavor: Record::Struct | Record::Unique,
            name,
            ..
        }
        | DeclKind::Enum { name, .. } => Some(name),
        _ => None,
    }
}

/// 普通函数、方法、结构和枚举的完整名字。追加过的声明按它找回原来的位置。类型追加以后，
/// 字段可以用 was 写明改名。
pub(in crate::release) fn plain_declaration(decl: &Decl) -> Option<String> {
    plain_function(decl).or_else(|| plain_type(decl).map(str::to_owned))
}

/// 能否独立追加。首次写下的类型没有可以改名的旧字段，写了 was 仍随模块一起重新引入。
pub(in crate::release) fn appendable(decl: &Decl) -> bool {
    match &decl.kind {
        DeclKind::Record { fields, .. } => {
            plain_type(decl).is_some() && fields.iter().all(|field| field.was.is_none())
        }
        _ => plain_declaration(decl).is_some(),
    }
}

// 默认值和回退的内部声明以类型名开头。扩展成员的内部声明以声明下标开头，不会与类型同名。
fn internal_owner(name: &str) -> Option<&str> {
    let local = name
        .strip_prefix("$default.")
        .or_else(|| name.strip_prefix("$variant."))?;
    local.split_once('.').map(|(owner, _)| owner)
}

/// 默认值和回退的内部声明换成写下它的类型，其余声明不变。
pub(in crate::release) fn written_owner(id: &Id) -> Cow<'_, Id> {
    if id.derivation().is_none()
        && let Some(owner) = internal_owner(&id.name)
    {
        return Cow::Owned(Id::named(id.pkg.clone(), owner.to_owned()));
    }
    Cow::Borrowed(id)
}

/// 方法所属类型的名字。类型写在别的模块时，这个名字在方法的模块里查不到追加记录。
pub(super) fn method_owner(method: &Id) -> Option<Id> {
    let (owner, _) = method.name.split_once('.')?;
    Some(Id::named(method.pkg.clone(), owner.to_owned()))
}

impl Introduction {
    fn added_type(&self, name: &str) -> Option<&Addition> {
        self.appended(name).filter(|entry| entry.is_type())
    }
}

impl Release {
    /// 声明最近一次单独引入的记录。改过签名的函数和接口以那次为准。
    pub(super) fn addition_of(&self, id: &Id) -> Option<&Addition> {
        let intro = self.archive.introductions.get(&id.pkg)?;
        intro.resigned(&id.name).or_else(|| self.appended_of(id))
    }

    /// 声明或类型的自有成员属于哪次追加，不看以后改过的签名。
    pub(super) fn appended_of(&self, id: &Id) -> Option<&Addition> {
        let intro = self.archive.introductions.get(&id.pkg)?;
        if let Some(entry) = intro.appended(&id.name) {
            return Some(entry);
        }
        if let Some(owner) = internal_owner(&id.name) {
            return intro.added_type(owner);
        }
        // 多数成员属于原有类型，不必为它们收集全部字段。
        let (owner, _) = id.name.split_once('.')?;
        intro.added_type(owner)?;
        self.member_addition(self.fields().get(&key(id))?)
    }

    // 扩展成员属于写下 extend 的模块。
    fn member_addition(&self, field: &Field<'_>) -> Option<&Addition> {
        let intro = self.archive.introductions.get(&field.owner.pkg)?;
        intro
            .added_type(&field.owner.name)
            .filter(|_| !field.extension)
    }

    /// 与类型同时引入的成员以那次追加为来源。
    pub(super) fn type_identity(&self, field: &Field<'_>) -> Check<Option<String>> {
        self.member_addition(field)
            .map(Addition::identity)
            .transpose()
    }

    pub(super) fn declares_type(&self, id: &Id) -> bool {
        let mut files = self.syntax().iter().map(|(_, file)| file);
        let file = files.find(|file| file.module.join(".") == id.pkg);
        file.is_some_and(|file| {
            let mut types = file.decls.iter().filter_map(plain_type);
            types.any(|name| name == id.name)
        })
    }

    pub(super) fn is_added_type(&self, id: &Id) -> bool {
        let intro = self.archive.introductions.get(&id.pkg);
        intro.is_some_and(|intro| intro.added_type(&id.name).is_some())
    }

    /// 成员在引入时的序号。追加类型的成员以类型的追加位置为准，不受其他声明发射次序的影响。
    pub(super) fn member_ordinal(&self, field: &Field<'_>) -> (usize, usize) {
        if field.extension {
            return field.ordinal;
        }
        let added = self.added_functions(field.package);
        match added.functions.iter().find(|(_, name)| *name == field.owner.name) {
            Some((at, _)) => (*at, field.ordinal.1),
            None => field.ordinal,
        }
    }

    /// 首次写下这个成员时的语法。
    pub(in crate::release) fn introduced_member<'a>(
        &'a self,
        file: &'a File,
        field: &Field<'_>,
    ) -> Cow<'a, File> {
        if let Some(added) = self.introduced_field(field) {
            return Cow::Owned(added);
        }
        let pkg = &self.modules()[field.package].pkg;
        if !field.extension {
            return self.introduced_file(file, field.owner);
        }
        let intro = self.archive.introductions.get(pkg);
        Cow::Borrowed(intro.map_or(file, |intro| &intro.file))
    }

    /// 类型或接口名 → 在签名、约束、字段、变体、接口实现、扩展或方法名中写到它的声明或成员。
    /// 函数体之外的引用没有执行节点，静态依赖图里看不到。
    pub(in crate::release) fn signature_users(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut users = BTreeMap::<String, BTreeSet<String>>::new();
        let mut record = |user: &str, ty: &Ty| {
            let mut names = BTreeSet::new();
            query::named(ty, &mut names);
            // 类型声明的结果就是它自己。
            for name in names.into_iter().filter(|name| name != user) {
                users.entry(name).or_default().insert(user.to_owned());
            }
        };
        let mut interfaces = vec![];
        for module in self.definitions_by_module() {
            for decl in &module.decls {
                let user = key(&decl.id);
                let bounds = decl.generics.iter().flat_map(|generic| match generic {
                    Generic::Declared { kind: GenericKind::Type { bounds }, .. } => bounds.as_slice(),
                    _ => &[],
                });
                let implemented = decl.implementation.as_ref().map(|item| &item.iface);
                interfaces.extend(bounds.chain(implemented).map(|iface| (key(iface), user.clone())));
                let methods = decl.members.iter().filter_map(|member| member.api.as_ref());
                for api in methods {
                    let params = api.params.iter().map(|param| &param.ty);
                    params.chain([&api.result]).for_each(|ty| record(&user, ty));
                }
                // 形参可以单独增减，各算一项。
                for param in &decl.api.params {
                    record(&signatures::parameter_name(&user, &param.key), &param.ty);
                }
                record(&user, &decl.api.result);
                // 字段和变体可以分别改动，接口的方法随接口一起。
                for member in &decl.members {
                    let data = member.api.is_none();
                    let member_key = data.then(|| self.member_key(&user, &member.name));
                    record(member_key.as_ref().unwrap_or(&user), &member.ty);
                }
                if let Some(implementation) = &decl.implementation {
                    let assoc = implementation.assoc.values();
                    assoc
                        .chain([&implementation.for_type])
                        .for_each(|ty| record(&user, ty));
                }
            }
            for extension in &module.extensions {
                let target = Ty::Named {
                    id: extension.target.clone(),
                };
                for member in &extension.members {
                    let user = self.member_key(&key(&extension.target), &member.name);
                    record(&user, &member.ty);
                    record(&user, &target);
                }
            }
        }
        for (iface, user) in interfaces {
            users.entry(iface).or_default().insert(user);
        }
        // 没有 self 的方法只在名字里写了所属的类型。
        for (method, found) in faux::method_owners(self.syntax().to_vec()) {
            let users = users.entry(key(&found.owner)).or_default();
            users.insert(key(&method));
        }
        users
    }
}
