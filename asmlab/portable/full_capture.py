"""只给归档裁判的临时副本接入热点采集和独立重放。"""
import argparse
from pathlib import Path


HERE = Path(__file__).resolve().parent


def edit(path, replacements):
    text = path.read_text(encoding='utf-8')
    for old, new in replacements:
        if text.count(old) != 1:
            raise ValueError(f'裁判插桩锚点不唯一：{path}：{old}')
        text = text.replace(old, new)
    path.write_text(text, encoding='utf-8')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('snapshot', type=Path)
    root = parser.parse_args().snapshot.resolve()
    if not root.is_relative_to(Path('/tmp').resolve()):
        parser.error('只允许修改 /tmp 中的归档副本')
    source = root / 'exec/src'
    (source / 'c34_capture.rs').write_bytes((HERE / 'full_capture.rs').read_bytes())
    edit(source / 'model.rs', [
        ('#[derive(Clone, Debug, PartialEq)]\nenum Body', '#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]\nenum Body'),
        ('#[derive(Clone, Debug, PartialEq)]\nstruct Cell', '#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]\nstruct Cell'),
        ('#[derive(Clone, Debug, Default, PartialEq)]\npub struct World {\n    roots:',
         '#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]\npub struct World {\n    #[serde(with="hot_roots")]\n    roots:'),
    ])
    with (source / 'model.rs').open('a', encoding='utf-8') as out:
        out.write('''
mod hot_roots {
    use super::*;
    pub(super) fn serialize<S: serde::Serializer>(map: &BTreeMap<Root,Cell>, serializer: S) -> Result<S::Ok,S::Error> {
        serializer.collect_seq(map.iter())
    }
    pub(super) fn deserialize<'a,D: serde::Deserializer<'a>>(deserializer: D) -> Result<BTreeMap<Root,Cell>,D::Error> {
        Ok(Vec::<(Root,Cell)>::deserialize(deserializer)?.into_iter().collect())
    }
}
''')
    edit(source / 'reference.rs', [
        ('type Addresses', '#[path="c34_capture.rs"]\nmod capture;\npub use capture::replay as replay_hot;\n\ntype Addresses'),
        ('#[derive(Clone, Debug, PartialEq)]\npub struct State', '#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]\npub struct State'),
        ('#[derive(Clone, Debug, PartialEq)]\npub struct Event', '#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]\npub struct Event'),
        ('#[derive(Clone, Debug, PartialEq)]\nstruct Launch', '#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]\nstruct Launch'),
        ('#[derive(Default)]\nstruct Outbox', '#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]\nstruct Outbox'),
        ('#[derive(Clone, Debug, PartialEq, Eq)]\npub struct ExecutionFault', '#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]\npub struct ExecutionFault'),
        ('#[derive(Clone, Debug, PartialEq)]\npub enum Status', '#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]\npub enum Status'),
        ('            let frame = state.task.segments.last_mut().unwrap();\n            let region',
         '            capture::enter(state,self);\n            let frame = state.task.segments.last_mut().unwrap();\n            let region'),
        ('                return Err(ExecutionFault {', '                let fault = ExecutionFault {'),
        ('                        ordinal,\n                    },\n                });',
         '                        ordinal,\n                    },\n                };\n                capture::stop(state,self,Err(fault.clone()));\n                return Err(fault);'),
        ('                if let Some(parent) = state.task.segments.last_mut() {',
         '                capture::returned(state,self,&finished,&result);\n                if let Some(parent) = state.task.segments.last_mut() {'),
        ('                if suspend {\n                    return Ok(Status::Suspended);',
         '                if suspend {\n                    capture::stop(state,self,Ok(Status::Suspended));\n                    return Ok(Status::Suspended);'),
    ])
    edit(root / 'pipeline/src/main.rs', [
        ('    let mut loaded = load_modules(artifacts, hosts, &script)?;',
         '''    let mut loaded = load_modules(artifacts, hosts, &script)?;
    if let Some(output) = std::env::var_os("C34_PROGRAM") {
        fs::write(output,loaded.program.to_string()).map_err(|error| error.to_string())?;
    }'''),
    ])
    (source / 'bin').mkdir(exist_ok=True)
    (source / 'bin/c34_replay.rs').write_text('''fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [program, samples, ..] = args.as_slice() else { panic!("用法：c34_replay 执行形 入口目录 [故障样本输出]") };
    let program = std::fs::read_to_string(program).unwrap().parse().unwrap();
    faux_exec::reference::replay_hot(&program,std::path::Path::new(samples),args.get(2).map(std::path::Path::new));
}
''', encoding='utf-8')


if __name__ == '__main__':
    main()
