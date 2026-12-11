//! 优化器取会话事实的接口，以及用到才记的记录。

use faux_exec::{
    abi::{Fact, Id},
    ir::Site,
};
use std::collections::BTreeSet;

/// 会话事实的提供方，由调用方实现；`mid` 不依赖具体会话。
pub trait Facts {
    /// 事实在构建时冻结的值。
    fn get(&self, key: &Fact) -> Option<Id>;

    /// 折叠位点依赖的常量或注册表事实。
    fn site_fact(&self, site: &Site) -> Option<Fact>;

    /// 未内联调用对应的入口事实键。
    fn callee(&self, region: &Id) -> Option<Fact> {
        let _ = region;
        None
    }
}

/// 不依赖会话的构形使用的事实来源。
pub struct NoFacts;

impl Facts for NoFacts {
    fn get(&self, _key: &Fact) -> Option<Id> {
        None
    }

    fn site_fact(&self, _site: &Site) -> Option<Fact> {
        None
    }
}

/// 一个区域的事实记录。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Record {
    used: Vec<Fact>,
    seen: BTreeSet<Fact>,
    sites: Vec<(Id, Fact)>,
    identity: Option<Fact>,
}

impl Record {
    /// 吸收被内联者的记录，并移除这个调用点对应的入口前提。
    pub(crate) fn inline_callee(&mut self, callee: &Id, other: &Record) {
        let keep = |fact: &Fact| !matches!(fact, Fact::Callee(key) if key.region == *callee);
        self.used.retain(keep);
        self.seen.retain(keep);
        for fact in other.used() {
            self.note(fact.clone());
        }
        if let Some(identity) = other.identity_key() {
            self.note(identity.clone());
        }
        for (site, fact) in other.sites() {
            self.site(site.clone(), fact.clone());
        }
    }

    /// 同一键只记第一次。
    pub fn note(&mut self, key: Fact) {
        if self.seen.insert(key.clone()) {
            self.used.push(key);
        }
    }

    /// 记下折叠位点及其声明事实。
    pub fn site(&mut self, site: Id, fact: Fact) {
        if !self.sites.iter().any(|(known, _)| *known == site) {
            self.sites.push((site, fact));
        }
    }

    /// 记下区域身份键。
    pub fn identity(&mut self, key: Fact) {
        self.identity = Some(key);
    }

    pub fn used(&self) -> &[Fact] {
        &self.used
    }

    pub fn sites(&self) -> &[(Id, Fact)] {
        &self.sites
    }

    pub fn identity_key(&self) -> Option<&Fact> {
        self.identity.as_ref()
    }

    pub fn folds(&self) -> bool {
        !self.sites.is_empty()
    }
}
