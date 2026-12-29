pub mod host;
mod ffi;
mod key;
mod ids;
pub use ids::{DenseIds, RuntimeIds};
pub use key::Key;
mod layout;
mod packed;
mod record_page;
mod simple;
mod world;
pub use layout::*;
pub use packed::{ARRAY_PAGE_ROWS, ArrayBackup, ArrayPage, NestedPage, Packed, WordMap};
use serde::{Deserialize, Serialize};
pub use simple::Simple;
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};
pub use world::*;

pub type Id = u32;
pub type Serial = u64;
pub(crate) fn fresh(clock: &mut Serial) -> Serial {
    *clock = clock.checked_add(1).expect("存在序号耗尽");
    *clock
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Value {
    Unit,
    Word(u64),
    Record(BTreeMap<Id, Value>),
    Case(Id, Box<Value>),
    Array(Vec<Value>),
    Map(BTreeMap<Key, Value>),
    Set(BTreeSet<Key>),
    Text(String),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fault {
    InvalidLocation,
    AlreadyInstalled,
    ResumeMismatch,
}
pub type Result<T> = std::result::Result<T, Fault>;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Derivation {
    Instance(Vec<String>),
    Weave { patch: String, notice: u32 },
    Layer(u32),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub source: String,
    pub path: Vec<Derivation>,
    pub ordinal: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultAt {
    pub kind: Fault,
    pub frame: u64,
    pub segment: u64,
    pub site: Site,
}
impl Fault {
    pub fn at(self, frame: u64, segment: u64, site: Site) -> FaultAt {
        FaultAt {
            kind: self,
            frame,
            segment,
            site,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Root {
    Local(u64, Id),
    Resource(Id),
    Component(u64, Id, Serial),
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Step {
    Field(Id),
    Case(Id),
    Index(i32),
    Key(Key),
}
pub type Witness = (Serial, Serial);
pub type Path = Vec<(Step, Witness)>;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub root: Root,
    pub path: Path,
}
impl Place {
    pub fn overlaps(&self, other: &Self) -> bool {
        self.root == other.root
            && (self.path.starts_with(&other.path) || other.path.starts_with(&self.path))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Edit {
    Write(Value),
    Put(Key, Value),
    Remove(Key),
    Insert(i32, Value),
    Erase(i32),
    Sort,
    Clear,
    Include(Key),
    Exclude(Key),
}
pub trait Storage: Clone {
    const PAGE_ROWS: u64;
    #[doc(hidden)]
    const FLAT_COMPONENTS: bool = false;
    #[doc(hidden)]
    fn from_flat_words(_shape: &Rc<AbiShape>, _words: &[u64]) -> Self { unreachable!() }
    #[doc(hidden)]
    fn flat_words(&self) -> &[u64] { unreachable!() }
    #[doc(hidden)]
    fn flat_words_mut(&mut self) -> &mut [u64] { unreachable!() }
    fn make(shape: &Rc<AbiShape>, value: &Value, clock: &mut Serial) -> Self;
    fn read(&self, path: &[(Step, Witness)]) -> Result<Value>;
    fn witness(&self, path: &[(Step, Witness)], step: Step) -> Result<Witness>;
    fn edit(
        &mut self,
        path: &[(Step, Witness)],
        edit: &Edit,
        clock: &mut Serial,
    ) -> Result<Option<Value>>;
}
