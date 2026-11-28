use super::*;

#[derive(Clone, Default)]
struct State {
    rows: BTreeMap<Root, Simple>,
    live: BTreeSet<u64>,
    mail: BTreeMap<Serial, Envelope>,
    numbers: Counters,
}
pub struct Oracle {
    state: State,
    checkpoint: Option<State>,
    declarations: BTreeMap<Kind, Declaration>,
    checkpoints: u64,
    opens: u64,
    places: Cell<u64>,
}
impl Default for Oracle {
    fn default() -> Self {
        let mut state = State::default();
        state.numbers.frame = 1;
        Self {
            state,
            checkpoint: None,
            declarations: BTreeMap::new(),
            checkpoints: 0,
            opens: 0,
            places: Cell::new(0),
        }
    }
}
impl Oracle {
    pub fn counts(&self) -> (u64, u64, u64) {
        (self.checkpoints, self.opens, self.places.get())
    }
    pub fn field_access(&self, kind: Kind, id: Id) -> (Option<Id>, usize, Rc<AbiShape>) {
        let decl = &self.declarations[&kind];
        if !matches!(kind, Kind::Local(_))
            && let Some((_, ty, _)) = decl.extensions.iter().find(|(field, ..)| *field == id)
        {
            return (Some(id), 0, ty.compile());
        }
        let shape = decl.merged().compile();
        let (offset, ty) = shape.field(id);
        (None, offset, ty.clone())
    }
    pub fn declare(&mut self, kind: Kind, decl: &Declaration) {
        assert!(
            self.checkpoint.is_none() && self.declarations.insert(kind, decl.clone()).is_none(),
            "声明冲突"
        );
    }
    pub fn begin(&mut self) {
        assert!(self.checkpoint.is_none(), "帧已打开");
        self.checkpoint = Some(self.state.clone());
        self.checkpoints += 1;
    }
    pub fn finish(&mut self, rollback: bool) {
        let old = self.checkpoint.take().expect("没有打开帧");
        if rollback {
            self.state = old;
        } else {
            self.state.numbers.frame += 1;
        }
    }
    pub fn frame(&self) -> u64 {
        self.state.numbers.frame
    }
    pub fn random(&mut self) -> u64 {
        let number = &mut self.state.numbers.random;
        *number = number
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *number
    }
    pub fn next_input(&mut self) -> u64 {
        fresh(&mut self.state.numbers.input)
    }
    pub fn spawn(&mut self) -> u64 {
        let born = fresh(&mut self.state.numbers.born);
        self.state.live.insert(born);
        born
    }
    fn create(&mut self, root: Root, kind: Kind, value: &Value) -> Place {
        let decl = &self.declarations[&kind];
        let mut value = value.clone();
        for (id, _, default) in &decl.extensions {
            let Value::Record(fields) = &mut value else {
                unreachable!()
            };
            fields.entry(*id).or_insert_with(|| default.clone());
        }
        let data = Simple::make(
            &decl.merged().compile(),
            &value,
            &mut self.state.numbers.witness,
        );
        assert!(self.state.rows.insert(root, data).is_none(), "重复创建");
        Place { root, path: vec![] }
    }
    pub fn resource(&mut self, id: Id, value: &Value) -> Place {
        self.create(Root::Resource(id), Kind::Resource(id), value)
    }
    pub fn local(&mut self, activation: u64, id: Id, value: &Value) -> Place {
        self.create(Root::Local(activation, id), Kind::Local(id), value)
    }
    pub fn leave(&mut self, activation: u64) {
        self.state
            .rows
            .retain(|root, _| !matches!(root,Root::Local(token,_) if *token==activation));
    }
    pub fn component(&self, born: u64, id: Id) -> Result<Root> {
        self.state
            .rows
            .keys()
            .copied()
            .find(
                |root| matches!(root,Root::Component(entity,kind,_) if *entity==born && *kind==id),
            )
            .ok_or(InvalidLocation)
    }
    pub fn install(&mut self, born: u64, id: Id, value: &Value) -> Result<Root> {
        if !self.state.live.contains(&born) {
            return Err(InvalidLocation);
        }
        if self.component(born, id).is_ok() {
            return Err(AlreadyInstalled);
        }
        let root = Root::Component(born, id, fresh(&mut self.state.numbers.install));
        self.create(root, Kind::Component(id), value);
        Ok(root)
    }
    pub fn detach(&mut self, born: u64, id: Id) -> Result<()> {
        let root = self.component(born, id)?;
        self.state.rows.remove(&root);
        Ok(())
    }
    pub fn destroy(&mut self, born: u64) -> Result<()> {
        if !self.state.live.remove(&born) {
            return Err(InvalidLocation);
        }
        self.state
            .rows
            .retain(|root, _| !matches!(root,Root::Component(entity,..) if *entity==born));
        Ok(())
    }
    pub fn place(&self, root: Root) -> Result<Place> {
        self.places.set(self.places.get() + 1);
        self.state.rows.get(&root).ok_or(InvalidLocation)?;
        Ok(Place { root, path: vec![] })
    }
    pub fn project(&self, place: &Place, step: Step) -> Result<Place> {
        let node = self.state.rows.get(&place.root).ok_or(InvalidLocation)?;
        let stamp = node.witness(&place.path, step.clone())?;
        let mut place = place.clone();
        place.path.push((step, stamp));
        Ok(place)
    }
    pub fn read(&self, place: &Place) -> Result<Value> {
        self.state
            .rows
            .get(&place.root)
            .ok_or(InvalidLocation)?
            .read(&place.path)
    }
    pub fn try_read(&self, place: &Place) -> Option<Value> {
        self.read(place).ok()
    }
    pub fn edit(&mut self, place: &Place, edit: &Edit) -> Result<Option<Value>> {
        self.state
            .rows
            .get_mut(&place.root)
            .ok_or(InvalidLocation)?
            .edit(&place.path, edit, &mut self.state.numbers.witness)
    }
    pub fn open(&mut self, query: &Query) -> Cursor {
        self.opens += 1;
        let mut rows = vec![];
        for &born in &self.state.live {
            if query
                .without
                .iter()
                .any(|id| self.component(born, *id).is_ok())
            {
                continue;
            }
            let Some(stamps) = query
                .required
                .iter()
                .map(|id| match self.component(born, *id) {
                    Ok(Root::Component(_, _, stamp)) => Some(stamp),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            rows.push(born);
            rows.extend(stamps);
        }
        Cursor {
            query: Rc::new(query.clone()),
            candidates: Rc::new(Candidates(rows)),
            next: 0,
            epoch: None,
        }
    }
    pub fn next_born(&self, cursor: &mut Cursor) -> Option<u64> {
        let width = 1 + cursor.query.required.len();
        while cursor.next < cursor.candidates.0.len() {
            let row = &cursor.candidates.0[cursor.next..cursor.next + width];
            cursor.next += width;
            let born = row[0];
            if self.state.live.contains(&born)
                && cursor
                    .query
                    .required
                    .iter()
                    .zip(&row[1..])
                    .all(|(&id, &stamp)| {
                        self.state
                            .rows
                            .contains_key(&Root::Component(born, id, stamp))
                    })
                && cursor
                    .query
                    .without
                    .iter()
                    .all(|id| self.component(born, *id).is_err())
            {
                return Some(born);
            }
        }
        None
    }
    pub fn row(&self, cursor: &mut Cursor) -> Option<Row> {
        let born = self.next_born(cursor)?;
        let place = |id: &Id| self.component(born, *id).and_then(|root| self.place(root));
        Some(Row {
            born,
            required: cursor
                .query
                .required
                .iter()
                .map(|id| place(id).unwrap())
                .collect(),
            optional: cursor
                .query
                .optional
                .iter()
                .map(|id| place(id).and_then(|p| self.read(&p)).ok())
                .collect(),
        })
    }
    pub fn enqueue(&mut self, segment: u64, packet: Packet) -> Serial {
        let id = fresh(&mut self.state.numbers.queue);
        self.state.mail.insert(
            id,
            Envelope {
                frame: self.frame(),
                segment,
                published: false,
                packet,
            },
        );
        id
    }
    pub fn publish(&mut self, segment: u64) {
        let frame = self.frame();
        for env in self.state.mail.values_mut() {
            if (env.frame, env.segment) == (frame, segment) {
                env.published = true
            }
        }
    }
    pub fn packets(&self) -> impl Iterator<Item = (Serial, &Envelope)> {
        self.state.mail.iter().map(|(&id, env)| (id, env))
    }
    pub fn events(&self, segment: u64, id: Id) -> impl Iterator<Item = &Value> {
        self.state.mail.values().filter_map(move |env| {
            let Packet::Event(kind, value) = &env.packet else {
                return None;
            };
            let visible = match self.frame().checked_sub(env.frame) {
                Some(0) => env.segment < segment,
                Some(1) => env.segment >= segment,
                _ => false,
            };
            (visible && env.published && *kind == id).then_some(value)
        })
    }
    pub fn take(&mut self, id: Serial) -> Option<Envelope> {
        self.state.mail.remove(&id)
    }
    pub fn resume(
        &mut self,
        id: Serial,
        session: &str,
        schemas: &[ResumeKey],
    ) -> Result<Continuation> {
        let env = self.state.mail.get(&id).ok_or(InvalidLocation)?;
        let Packet::Task(task) = &env.packet else {
            unreachable!()
        };
        if task.session != session || task.schemas != schemas {
            return Err(Fault::ResumeMismatch);
        }
        if !env.published {
            return Err(InvalidLocation);
        }
        let task = task.clone();
        self.state.mail.remove(&id);
        Ok(task)
    }
}
