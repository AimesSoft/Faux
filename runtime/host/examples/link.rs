//! 构建阶段输出可信应用目录，以及可随 C 宿主一起静态链接的同一份发布物。
use faux_native::{
    aot::infer_domains,
    bundle::{StaticBundle, StaticEntry},
    delivery::{Executable, Profile},
};
use faux_pipeline::release::Release;
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let path = args.next().ok_or("缺少程序发布物")?;
    let out = PathBuf::from(args.next().ok_or("缺少输出路径")?);
    fs::create_dir_all(&out)?;
    let release = Release::decode(&fs::read_to_string(path)?)?;
    let script = serde_json::from_str(r#"{"frames":0}"#)?;
    let loaded = release.load(&script)?;
    let (catalog, image) = StaticBundle::build(&loaded, None, &infer_domains(&loaded))?;
    fs::write(out.join("catalog.json"), serde_json::to_vec(&catalog)?)?;
    let (_, source) = image.hosted_source().unwrap_or_default();
    fs::write(out.join("n3.h"), include_str!("../../include/n3.h"))?;
    fs::write(out.join("hosted.c"), source)?;
    fs::write(out.join("program.ll"), image.ll)?;
    let mut bindings = String::from(
        "#include \"n3.h\"\n#include \"faux_host.h\"\n\
         typedef uint32_t (*FauxBridge)(void *,uint64_t,uint64_t,uint64_t,uint64_t,uint64_t *,const uint64_t *);\n\
         void *resolve(FauxSpan name) {\n",
    );
    for (name, entry) in catalog.static_entries() {
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("静态入口名无效".into());
        }
        let args = match entry {
            StaticEntry::Bridge => "void *,uint64_t *,uint64_t *,FauxBridge,uint64_t *,const uint64_t *,const uint64_t *,uint64_t",
            StaticEntry::Hosted => "const N3RegionContextV2 *,void *",
            StaticEntry::Field => "const N3RegionContext *,void *",
        };
        bindings.push_str(&format!(
            "extern uint32_t {name}({args});\nif(name.len=={n} && !memcmp(name.data,\"{name}\",{n})) return (void*)&{name};\n",
            n = name.len()
        ));
    }
    bindings.push_str("return NULL;\n}\n");
    fs::write(out.join("symbols.c"), bindings)?;
    Executable::build(release, script, &out.join("cache"), Profile::Interpreter)?
        .export(&out.join("application"))?;
    Ok(())
}
