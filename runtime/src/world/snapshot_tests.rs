use super::*;

fn setup_world<S: Storage>() -> World<S> {
    let mut world = World::<S>::default();
    // 组件 0：定长记录
    world.declare(
        Kind::Component(0),
        &Declaration {
            base: Layout::Record(vec![
                (0, Layout::Scalar(Scalar::I32)),
                (1, Layout::Scalar(Scalar::I32)),
            ]),
            extensions: vec![],
        },
    );
    // 组件 1：含动态容器与扩展侧列
    world.declare(
        Kind::Component(1),
        &Declaration {
            base: Layout::Record(vec![
                (0, Layout::Text),
                (1, Layout::Array(Box::new(Layout::Word))),
            ]),
            extensions: vec![(2, Layout::Word, Value::Word(99))],
        },
    );
    // 组件 2：单元布局
    world.declare(
        Kind::Component(2),
        &Declaration {
            base: Layout::Unit,
            extensions: vec![],
        },
    );
    // 资源 0：标量资源
    world.declare(
        Kind::Resource(0),
        &Declaration {
            base: Layout::Scalar(Scalar::I32),
            extensions: vec![],
        },
    );
    // 资源 1：包含 [i32] 数组与标量的记录资源
    world.declare(
        Kind::Resource(1),
        &Declaration {
            base: Layout::Record(vec![
                (0, Layout::Array(Box::new(Layout::Scalar(Scalar::I32)))),
                (1, Layout::Word),
            ]),
            extensions: vec![],
        },
    );
    world
}

type WorldSnapshot = (
    (u64, u64, u64, u64),
    Vec<u64>,
    Vec<(Id, Value)>,
    Vec<(u64, Vec<(Id, Serial, Value)>)>,
);

fn export_world<S: Storage>(world: &World<S>) -> WorldSnapshot {
    let counters = world.counters();
    let live = world.live_entities();
    let resources = vec![
        (0, world.read_resource(0).unwrap()),
        (1, world.read_resource(1).unwrap()),
    ];
    let entities = live
        .iter()
        .map(|&id| (id, world.entity_components(id).unwrap()))
        .collect();
    (counters, live, resources, entities)
}

fn run_export_and_restore_roundtrip<S: Storage>() {
    let mut world = setup_world::<S>();
    world.resource(0, &Value::Word(7));
    world.resource(
        1,
        &Value::Record(
            [
                (
                    0,
                    Value::Array(vec![Value::Word(10), Value::Word(20), Value::Word(30)]),
                ),
                (1, Value::Word(55)),
            ]
            .into(),
        ),
    );

    world.begin();
    let e1 = world.spawn();
    let e2 = world.spawn();
    let e3 = world.spawn();
    let e4 = world.spawn();
    let e5 = world.spawn();
    assert_eq!((e1, e2, e3, e4, e5), (1, 2, 3, 4, 5));

    // 安装顺序故意与组件 Id 不同，以验证 entity_components 按组件 Id 升序输出。
    world.install(e1, 2, &Value::Unit).unwrap();
    world
        .install(
            e1,
            0,
            &Value::Record([(0, Value::Word(1)), (1, Value::Word(2))].into()),
        )
        .unwrap();
    world
        .install(
            e2,
            0,
            &Value::Record([(0, Value::Word(3)), (1, Value::Word(4))].into()),
        )
        .unwrap();
    world
        .install(
            e3,
            1,
            &Value::Record(
                [
                    (0, Value::Text("tide".to_owned())),
                    (1, Value::Array(vec![Value::Word(8), Value::Word(9)])),
                    (2, Value::Word(123)),
                ]
                .into(),
            ),
        )
        .unwrap();
    // 卸载并重装，制造非连续的 install 序号
    world.detach(e1, 0).unwrap();
    world
        .install(
            e1,
            0,
            &Value::Record([(0, Value::Word(11)), (1, Value::Word(22))].into()),
        )
        .unwrap();
    world
        .install(
            e4,
            0,
            &Value::Record([(0, Value::Word(44)), (1, Value::Word(45))].into()),
        )
        .unwrap();
    world
        .install(
            e5,
            0,
            &Value::Record([(0, Value::Word(50)), (1, Value::Word(51))].into()),
        )
        .unwrap();
    // 销毁中间实体留墓碑
    world.destroy(e2).unwrap();
    world.destroy(e4).unwrap();
    world.finish(false);

    // 再推进一帧，写入邮件与窗口
    world.begin();
    world.enqueue(1, Packet::Event(0, Value::Word(999)));
    world.publish(1);
    let schema = FrameSchema::new(&[1]).unwrap();
    let _win = world.windows.open(&schema);
    world.finish(false);

    // 校验只读导出 API
    assert_eq!(world.live_entities(), vec![1, 3, 5]);
    assert_eq!(world.entity_components(0), Err(InvalidLocation));
    assert_eq!(world.entity_components(2), Err(InvalidLocation));
    assert_eq!(world.entity_components(4), Err(InvalidLocation));
    assert_eq!(world.read_resource(99), Err(InvalidLocation));
    let e1_comps = world.entity_components(1).unwrap();
    assert_eq!(e1_comps.iter().map(|(id, _, _)| *id).collect::<Vec<_>>(), vec![0, 2]);
    // 组件 0 重装过，install 序号大于组件 2
    assert!(e1_comps[0].1 > e1_comps[1].1);

    let snapshot = export_world(&world);
    let ((frame, born, installs, witness), _, ref resources, ref entities) = snapshot;
    assert_eq!((frame, born), (3, 5));

    // 恢复到另一个已经有不同旧数据、旧查询缓存和邮件的世界（故意倒序传入 entities）
    let mut restored = setup_world::<S>();
    restored.resource(0, &Value::Word(999));
    let old = restored.spawn();
    restored
        .install(
            old,
            0,
            &Value::Record([(0, Value::Word(888)), (1, Value::Word(777))].into()),
        )
        .unwrap();
    let _old_cursor = restored.open(&Query {
        required: vec![0],
        ..Query::default()
    });
    restored.enqueue(0, Packet::Event(0, Value::Word(123)));

    let mut reversed_entities = entities.clone();
    reversed_entities.reverse();
    restored
        .restore_snapshot(
            frame,
            born,
            installs,
            witness,
            resources.clone(),
            reversed_entities,
        )
        .unwrap();

    // 恢复后导出结果完全一致，且旧邮件已清空
    assert_eq!(export_world(&restored), snapshot);
    assert_eq!(restored.packets().count(), 0);
    assert_eq!(restored.entity_components(2), Err(InvalidLocation));
    assert_eq!(restored.entity_components(4), Err(InvalidLocation));
    assert_eq!(restored.entity_slot(2), Err(InvalidLocation));
    assert_eq!(restored.entity_slot(4), Err(InvalidLocation));

    // 新 spawn 必须从 born + 1 起步，绝不复用已销毁的 2 或 4；新 install 必须从 installs + 1 起步。
    let e6 = restored.spawn();
    assert_eq!(e6, born + 1);
    let root6 = restored
        .install(
            e6,
            0,
            &Value::Record([(0, Value::Word(60)), (1, Value::Word(61))].into()),
        )
        .unwrap();
    let Root::Component(id6, comp6, inst6) = root6 else {
        unreachable!()
    };
    assert_eq!((id6, comp6, inst6), (born + 1, 0, installs + 1));
    assert_eq!(restored.live_entities(), vec![1, 3, 5, 6]);
    assert_eq!(restored.entity_slot(2), Err(InvalidLocation));
    assert_eq!(restored.entity_slot(4), Err(InvalidLocation));

    // 查询按 born 升序命中所有带组件 0 的实体（1, 5, 6）
    let mut cursor = restored.open(&Query {
        required: vec![0],
        ..Query::default()
    });
    let mut queried = Vec::new();
    while let Some(id) = restored.next_born(&mut cursor) {
        queried.push(id);
    }
    assert_eq!(queried, vec![1, 5, 6]);
}

#[test]
fn export_and_restore_roundtrip_fast_and_reference() {
    run_export_and_restore_roundtrip::<Packed>();
    run_export_and_restore_roundtrip::<Simple>();
}

#[test]
fn restore_snapshot_rejects_invalid_inputs_without_mutating_world() {
    let mut world = setup_world::<Packed>();
    world.resource(0, &Value::Word(101));
    world.resource(
        1,
        &Value::Record([(0, Value::Array(vec![Value::Word(1)])), (1, Value::Word(2))].into()),
    );
    let e1 = world.spawn();
    let e2 = world.spawn();
    world
        .install(
            e1,
            0,
            &Value::Record([(0, Value::Word(10)), (1, Value::Word(20))].into()),
        )
        .unwrap();
    world.destroy(e2).unwrap();
    world.enqueue(0, Packet::Event(0, Value::Word(77)));

    let before = export_world(&world);
    let valid_res = vec![
        (0, Value::Word(5)),
        (
            1,
            Value::Record([(0, Value::Array(vec![Value::Word(3)])), (1, Value::Word(4))].into()),
        ),
    ];
    let valid_comp = Value::Record([(0, Value::Word(1)), (1, Value::Word(2))].into());

    let assert_unchanged = |world: &World<Packed>| {
        assert_eq!(export_world(world), before);
        assert_eq!(world.packets().count(), 1);
    };

    // 1. 实体 id > born
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            valid_res.clone(),
            vec![(3, vec![(0, 1, valid_comp.clone())])],
        ),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);

    // 2. 实体 id == 0
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            valid_res.clone(),
            vec![(0, vec![(0, 1, valid_comp.clone())])],
        ),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);

    // 3. 重复实体 id
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            valid_res.clone(),
            vec![
                (1, vec![(0, 1, valid_comp.clone())]),
                (1, vec![(2, 2, Value::Unit)]),
            ],
        ),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);

    // 4. 同一实体重复组件
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            valid_res.clone(),
            vec![(1, vec![(0, 1, valid_comp.clone()), (0, 2, valid_comp.clone())])],
        ),
        Err(AlreadyInstalled)
    );
    assert_unchanged(&world);

    // 5. 组件 install > installs 或 install == 0
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            valid_res.clone(),
            vec![(1, vec![(0, 6, valid_comp.clone())])],
        ),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            valid_res.clone(),
            vec![(1, vec![(0, 0, valid_comp.clone())])],
        ),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);

    // 6. 未声明的组件或资源、重复资源
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            valid_res.clone(),
            vec![(1, vec![(99, 1, Value::Unit)])],
        ),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);
    assert_eq!(
        world.restore_snapshot(10, 2, 5, 5, vec![(99, Value::Word(1))], vec![]),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            vec![(0, Value::Word(1)), (0, Value::Word(2))],
            vec![],
        ),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);

    // 7. 值不符合布局（组件 / 资源）
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            vec![(0, Value::Text("bad".to_owned()))],
            vec![],
        ),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            valid_res.clone(),
            vec![(1, vec![(0, 1, Value::Record([(0, Value::Word(1))].into()))])],
        ),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);

    // 8. 缺少声明过的资源：只带资源 0，其余全部合法
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            vec![(0, Value::Word(5))],
            vec![(1, vec![(0, 1, valid_comp.clone())])],
        ),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);

    // 9. 事务进行中不允许恢复，且原世界丝毫未变
    world.begin();
    assert_eq!(
        world.restore_snapshot(
            10,
            2,
            5,
            5,
            valid_res,
            vec![(1, vec![(0, 1, valid_comp)])],
        ),
        Err(InvalidLocation)
    );
    assert_unchanged(&world);
    world.finish(true);
    assert_unchanged(&world);
}
