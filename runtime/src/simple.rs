use super::*;
use Fault::InvalidLocation;

#[derive(Clone)]
pub struct Simple {
    stamp: Serial,
    body: Body,
}
#[derive(Clone)]
enum Body {
    Leaf(Value),
    Record(BTreeMap<Id, Simple>),
    Case(Id, Box<Simple>),
    Array(Vec<Simple>),
    Map(BTreeMap<Key, Simple>),
}
impl Simple {
    fn from(value: &Value, clock: &mut Serial) -> Self {
        let stamp = fresh(clock);
        let body = match value {
            Value::Record(fields) => Body::Record(
                fields
                    .iter()
                    .map(|(id, value)| (*id, Self::from(value, clock)))
                    .collect(),
            ),
            Value::Case(tag, value) => Body::Case(*tag, Box::new(Self::from(value, clock))),
            Value::Array(items) => {
                Body::Array(items.iter().map(|value| Self::from(value, clock)).collect())
            }
            Value::Map(map) => Body::Map(
                map.iter()
                    .map(|(key, value)| (key.clone(), Self::from(value, clock)))
                    .collect(),
            ),
            value => Body::Leaf(value.clone()),
        };
        Self { stamp, body }
    }
    fn value(&self) -> Value {
        match &self.body {
            Body::Leaf(value) => value.clone(),
            Body::Case(tag, item) => Value::Case(*tag, Box::new(item.value())),
            Body::Record(fields) => Value::Record(
                fields
                    .iter()
                    .map(|(id, item)| (*id, item.value()))
                    .collect(),
            ),
            Body::Map(map) => Value::Map(
                map.iter()
                    .map(|(key, item)| (key.clone(), item.value()))
                    .collect(),
            ),
            Body::Array(items) => Value::Array(items.iter().map(Simple::value).collect()),
        }
    }
    fn assign(&mut self, new: Simple) {
        match (&mut self.body, new.body) {
            (Body::Record(fields), Body::Record(values)) => {
                for (id, value) in values {
                    fields.get_mut(&id).unwrap().assign(value)
                }
            }
            (Body::Case(tag, item), Body::Case(other, value)) if *tag == other => {
                item.assign(*value)
            }
            (body, value) => *body = value,
        }
    }
    fn child(&self, step: Step) -> Result<&Simple> {
        match (&self.body, step) {
            (Body::Record(fields), Step::Field(id)) => fields.get(&id),
            (Body::Case(tag, item), Step::Case(id)) if *tag == id => Some(item.as_ref()),
            (Body::Array(items), Step::Index(index)) => items.get(index as usize),
            (Body::Map(map), Step::Key(key)) => map.get(&key),
            _ => None,
        }
        .ok_or(InvalidLocation)
    }
    fn child_mut(&mut self, step: Step) -> Result<&mut Simple> {
        match (&mut self.body, step) {
            (Body::Record(fields), Step::Field(id)) => fields.get_mut(&id),
            (Body::Case(tag, item), Step::Case(id)) if *tag == id => Some(item.as_mut()),
            (Body::Array(items), Step::Index(index)) => items.get_mut(index as usize),
            (Body::Map(map), Step::Key(key)) => map.get_mut(&key),
            _ => None,
        }
        .ok_or(InvalidLocation)
    }
    fn locate(&self, path: &[(Step, Witness)]) -> Result<&Simple> {
        let mut node = self;
        for (step, stamp) in path {
            node = node.child(step.clone())?;
            if matches!(step, Step::Field(_)) && *stamp == (0, 0) {
                continue;
            }
            if stamp.0 != 0 || node.stamp != stamp.1 {
                return Err(InvalidLocation);
            }
        }
        Ok(node)
    }
}
impl Storage for Simple {
    const PAGE_ROWS: u64 = 1;
    fn make(_: &Rc<AbiShape>, value: &Value, clock: &mut Serial) -> Self {
        Self::from(value, clock)
    }
    fn read(&self, path: &[(Step, Witness)]) -> Result<Value> {
        Ok(self.locate(path)?.value())
    }
    fn witness(&self, path: &[(Step, Witness)], step: Step) -> Result<Witness> {
        Ok((0, self.locate(path)?.child(step)?.stamp))
    }
    fn edit(
        &mut self,
        path: &[(Step, Witness)],
        edit: &Edit,
        clock: &mut Serial,
    ) -> Result<Option<Value>> {
        let mut node = self;
        for (step, stamp) in path {
            node = node.child_mut(step.clone())?;
            if matches!(step, Step::Field(_)) && *stamp == (0, 0) {
                continue;
            }
            if stamp.0 != 0 || node.stamp != stamp.1 {
                return Err(InvalidLocation);
            }
        }
        match (&mut node.body, edit) {
            (_, Edit::Write(value)) => node.assign(Self::from(value, clock)),
            (Body::Map(map), Edit::Put(key, value)) => {
                let new = Self::from(value, clock);
                if let Some(old) = map.get_mut(key) {
                    old.assign(new)
                } else {
                    map.insert(key.clone(), new);
                }
            }
            (Body::Map(map), Edit::Remove(key)) => {
                return Ok(map.remove(key).map(|item| item.value()));
            }
            (Body::Array(items), Edit::Insert(index, value)) => {
                let index = *index as usize;
                if index > items.len() {
                    return Err(InvalidLocation);
                }
                items.insert(index, Self::from(value, clock));
                for item in &mut items[index..] {
                    item.stamp = fresh(clock)
                }
            }
            (Body::Array(items), Edit::Erase(index)) => {
                let index = *index as usize;
                if index >= items.len() {
                    return Err(InvalidLocation);
                }
                items.remove(index);
                for item in &mut items[index..] {
                    item.stamp = fresh(clock)
                }
            }
            (Body::Array(items), Edit::Sort) => {
                items.sort_by_key(|item| {
                    let Value::Word(word) = item.value() else {
                        unreachable!()
                    };
                    word as i32
                });
                for item in items {
                    item.stamp = fresh(clock)
                }
            }
            (Body::Array(items), Edit::Clear) => items.clear(),
            (Body::Leaf(Value::Set(keys)), Edit::Include(key)) => {
                return Ok(Some(Value::Word(keys.insert(key.clone()) as u64)));
            }
            (Body::Leaf(Value::Set(keys)), Edit::Exclude(key)) => {
                return Ok(Some(Value::Word(keys.remove(key) as u64)));
            }
            _ => unreachable!(),
        }
        Ok(None)
    }
}
