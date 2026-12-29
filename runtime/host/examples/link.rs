//! 构建阶段输出可信应用目录，以及可随 C 宿主一起静态链接的同一份发布物。
use faux_native::{
    bundle::{StaticBundle, StaticEntry},
    delivery::{Executable, Profile},
};
use faux_pipeline::release::Release;
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let path = args.next().ok_or("缺少程序发布物")?;
    let out = PathBuf::from(args.next().ok_or("缺少输出路径")?);
    let static_only = match args.next() {
        None => false,
        Some(flag) if flag == "--static-only" && args.next().is_none() => true,
        _ => return Err("用法：link 发布物 输出目录 [--static-only]".into()),
    };
    fs::create_dir_all(&out)?;
    let release = Release::decode(&fs::read_to_string(path)?)?;
    let limits = Default::default();
    let loaded = release.load_program(limits)?;
    let (catalog, image) = StaticBundle::build(&loaded, None, &loaded.execution_domains())?;
    let bytes = serde_json::to_vec(&catalog)?;
    let id = faux_host::linked_identity(&release, &bytes);
    fs::write(out.join("catalog.json"), bytes)?;
    let (_, mut source) = image.hosted_source().unwrap_or_default();
    fs::write(out.join("n3.h"), include_str!("../../include/n3.h"))?;
    fs::write(
        out.join("faux_host.h"),
        include_str!("../../include/faux_host.h"),
    )?;
    // 两个对象都要和地址表来自同一发布物。只核对 regionN 不能区分同形的新常量。
    source.push_str(&format!("\nvoid {id}_hosted(void) {{}}\n"));
    let mut ll = image.ll;
    ll.push_str(&format!("\ndefine void @{id}_program() {{ ret void }}\n"));
    fs::write(out.join("hosted.c"), source)?;
    fs::write(out.join("program.ll"), ll)?;
    let mut bindings = String::from(
        "#include \"n3.h\"\n#include \"faux_host.h\"\n\
         #if defined(__clang__) && !__STDC_HOSTED__\n#define memcmp __builtin_memcmp\n#endif\n\
         typedef uint32_t (*FauxBridge)(void *,uint64_t,uint64_t,uint64_t,uint64_t,uint64_t *,const uint64_t *);\n\
         void *resolve(FauxSpan name) {\n",
    );
    bindings.push_str(&format!(
        "extern void {id}_program(void);\nextern void {id}_hosted(void);\n\
         if(name.len==sizeof(FAUX_LINKED_IDENTITY)-1 && !memcmp(name.data,FAUX_LINKED_IDENTITY,name.len)) return (void*)&{id}_program;\n\
         if(name.len=={n} && !memcmp(name.data,\"{id}\",{n})) return (void*)&{id}_hosted;\n",
        n = id.len()
    ));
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
    if !static_only {
        Executable::build_program(release, limits, &out.join("cache"), Profile::Interpreter)?
            .export(&out.join("application"))?;
    }
    Ok(())
}
