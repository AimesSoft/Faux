//! 对跑 VM 采样中的组件绑定、查询复核、类型化标量读和定长写。
use faux_runtime::*;
use std::{hint::black_box, time::Instant};

const COMPONENT: Id = 7;
const RESOURCE: Id = 8;
const FIELD: Id = 10;
const ROWS: usize = 192;
const PASSES: usize = 2048;

fn record(word: u64) -> Value {
    Value::Record([(FIELD, Value::Word(word))].into())
}

fn measure<T>(items: &[T], mut operation: impl FnMut(&T)) -> f64 {
    let start = Instant::now();
    for _ in 0..PASSES {
        for item in black_box(items) {
            operation(item);
        }
    }
    start.elapsed().as_nanos() as f64 / (items.len() * PASSES) as f64
}

fn pair(reverse: bool, mut old: impl FnMut() -> f64, mut new: impl FnMut() -> f64) -> (f64, f64) {
    if reverse {
        let new = new();
        (old(), new)
    } else {
        (old(), new())
    }
}

fn main() {
    let mut world = Fast::default();
    let declaration = Declaration {
        base: Layout::Record(vec![(FIELD, Layout::Word)]),
        extensions: vec![],
    };
    world.declare(Kind::Component(COMPONENT), &declaration);
    world.declare(Kind::Resource(RESOURCE), &declaration);
    let resource = world.resource(RESOURCE, &record(45));
    let resource_field = world.project(&resource, Step::Field(FIELD)).unwrap();
    for value in 0..ROWS {
        let born = world.spawn();
        world
            .install(born, COMPONENT, &record(value as u64))
            .unwrap();
    }
    let column = world.link_component_column(COMPONENT).unwrap();
    let projection = world.link_root_fields(Kind::Component(COMPONENT)).unwrap();
    let projection_check = world.link_bound_field_check(COMPONENT, FIELD).unwrap();
    let span = world.link_field_span(COMPONENT, &[FIELD]).unwrap();
    let resource_plan = world.link_resource_word(RESOURCE, &[FIELD]).unwrap();
    let query = Query {
        required: vec![COMPONENT],
        ..Query::default()
    };
    let mut rows = Vec::new();
    world.visit_query_bound(&query, |slot, roots| {
        let bound = roots[0];
        let place = world
            .project(&world.place(bound.root()).unwrap(), Step::Field(FIELD))
            .unwrap();
        rows.push((slot.generation, bound, place));
    });
    for (born, bound, place) in &rows {
        assert_eq!(world.bind_component(*born, &column).unwrap(), *bound);
        assert_eq!(
            world.read(place),
            Ok(Value::Word(
                world.bound_row_words(*bound, &span).unwrap()[0]
            ))
        );
    }
    assert_eq!(
        world.read(&resource_field),
        Ok(Value::Word(
            world.load_resource_word(&resource_plan).unwrap()
        ))
    );

    println!(
        "样本 组件绑定旧/新 查询安装复核旧/新 组件通用读旧/新 资源标量读旧/新 已备份定长写旧/新 组件定长读旧/新 一级字段投影逻辑根/定位根 定位根构造路径/仅验见证（ns/次）"
    );
    for sample in 0..24 {
        let reverse = sample % 4 == 1 || sample % 4 == 2;
        let bind = pair(
            reverse,
            || {
                measure(&rows, |(born, _, _)| {
                    black_box(Place {
                        root: world.component(*born, COMPONENT).unwrap(),
                        path: vec![],
                    });
                })
            },
            || {
                measure(&rows, |(born, _, _)| {
                    black_box(world.bind_component(*born, black_box(&column)).unwrap());
                })
            },
        );
        let installed = pair(
            reverse,
            || {
                measure(&rows, |(born, _, place)| {
                    black_box(world.component(*born, COMPONENT) == Ok(place.root));
                })
            },
            || {
                measure(&rows, |(_, bound, _)| {
                    black_box(
                        world
                            .check_bound_component(*bound, black_box(&column))
                            .is_ok(),
                    );
                })
            },
        );
        let read = pair(
            reverse,
            || {
                measure(&rows, |(_, _, place)| {
                    let Value::Word(word) = world.read(place).unwrap() else {
                        unreachable!()
                    };
                    black_box(word);
                })
            },
            || {
                measure(&rows, |(_, bound, _)| {
                    black_box(world.bound_row_words(*bound, black_box(&span)).unwrap()[0]);
                })
            },
        );
        let fixed_read = pair(
            reverse,
            || {
                measure(&rows, |(_, _, place)| {
                    black_box(world.row_words(place.root, black_box(&span)).unwrap()[0]);
                })
            },
            || {
                measure(&rows, |(_, bound, _)| {
                    black_box(world.bound_row_words(*bound, black_box(&span)).unwrap()[0]);
                })
            },
        );
        let project = pair(
            reverse,
            || {
                let mut target = rows[0].2.clone();
                measure(&rows, |(_, _, place)| {
                    world.project_root_field_into(place.root, black_box(&projection), black_box(FIELD), &mut target).unwrap();
                    black_box(&target);
                })
            },
            || {
                let mut target = rows[0].2.clone();
                measure(&rows, |(_, bound, _)| {
                    world.project_bound_field_into(*bound, black_box(&projection), black_box(FIELD), &mut target).unwrap();
                    black_box(&target);
                })
            },
        );
        let project_check = pair(
            reverse,
            || {
                let mut target = rows[0].2.clone();
                measure(&rows, |(_, bound, _)| {
                    world.project_bound_field_into(*bound, black_box(&projection), black_box(FIELD), &mut target).unwrap();
                    black_box(&target);
                })
            },
            || {
                measure(&rows, |(_, bound, _)| {
                    world.check_bound_field(*bound, black_box(&projection_check)).unwrap();
                })
            },
        );
        let resource_read = pair(
            reverse,
            || {
                measure(&rows, |_| {
                    let Value::Word(word) = world.read(black_box(&resource_field)).unwrap() else {
                        unreachable!()
                    };
                    black_box(word);
                })
            },
            || {
                measure(&rows, |_| {
                    black_box(world.load_resource_word(black_box(&resource_plan)).unwrap());
                })
            },
        );
        world.begin();
        for (_, bound, _) in &rows {
            world.bound_row_words_mut(*bound, &span).unwrap()[0] = 11;
        }
        let mut write = |linked| {
            measure(&rows, |(_, bound, place)| {
                let word = black_box(12);
                if linked {
                    world.bound_row_words_mut(*bound, black_box(&span)).unwrap()[0] = word;
                } else {
                    world.row_words_mut(place.root, black_box(&span)).unwrap()[0] = word;
                }
            })
        };
        let write = if reverse {
            let new = write(true);
            (write(false), new)
        } else {
            (write(false), write(true))
        };
        world.finish(true);
        println!(
            "{sample} {}",
            [bind, installed, read, resource_read, write, fixed_read, project, project_check]
                .into_iter()
                .map(|(old, new)| format!("{old:.3} {new:.3}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
}
