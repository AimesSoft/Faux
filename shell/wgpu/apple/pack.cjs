#!/usr/bin/env node
// 在调用方的目录里组装静态本体、独立模组、资源和 Xcode 工程。
const fs = require("node:fs");
const path = require("node:path");
const {execFileSync} = require("node:child_process");
const {parseArgs} = require("node:util");
const root = path.resolve(__dirname, "../../..");
const option = {type: "string"};
const {values: args, positionals} = parseArgs({allowPositionals:true, options:{
  name:option, out:option, call:option, assets:option, controls:option, id:option,
  mod:{...option, multiple:true}, targets:option
}});
if (!args.out || !args.name || !args.call || !positionals.length)
  throw Error("用法：node pack.cjs --name 名称 --out 目录 --call 模块.函数 [--assets 目录] [--controls 配置.json] [--mod 文件] 源文件…");
const out = path.resolve(args.out);
const manifest = path.join(root,"shell/apple/native/Cargo.toml");
const target = path.resolve(process.env.CARGO_TARGET_DIR || path.join(root,"target"));
const platforms = {mac:"darwin", phone:"ios", sim:"ios-sim"};
const builds = (args.targets || "sim,phone,mac").split(",");
if (!builds.every(b => Object.hasOwn(platforms,b))) throw Error("目标须为 sim、phone 或 mac");
function run(...cmd) {
  execFileSync("nice",["-n","10", ...cmd], {cwd:out, stdio:"inherit", env:{
    ...process.env, CARGO_TARGET_DIR:target, FAUX_STATIC_DIR:path.join(content,"Static"),
    PATH:process.env.PATH + ":/opt/homebrew/opt/llvm/bin"
  }});
}
function write(file, object) {
  fs.writeFileSync(path.join(out,file), JSON.stringify(object,null,2));
}
fs.mkdirSync(out,{recursive:true});
// 每次重新打包都选新目录，避免把已经停用的模组或资源混进应用。
const content = fs.mkdtempSync(path.join(out,"Content-"));
const bundle = path.basename(content);
// 固定和静态库匹配的界面，保证仓库后续更新不影响已经生成的工程。
fs.cpSync(path.join(__dirname,"App"),path.join(content,"App"),{recursive:true});
fs.copyFileSync(path.join(__dirname,"Surface.h"),path.join(content,"Surface.h"));
const sources = positionals.map(p => fs.realpathSync(p));
const mods = (args.mod || []).map(p => fs.realpathSync(p));
write("pack.json",{out:content, call:args.call, sources, mods});
run("cargo","build","-j","5","--locked","--release","--manifest-path",path.join(root,"shell/apple/native/pack/Cargo.toml"));
run(path.join(target,"release/faux-apple-pack"),"pack.json");
const assets = path.join(content,"Assets");
if (args.assets) {
  const src = fs.realpathSync(args.assets);
  if (out === src || out.startsWith(src + path.sep)) throw Error("资源目录不能包含输出目录");
  fs.cpSync(src,assets,{recursive:true,filter:p=>{
    if (fs.lstatSync(p).isSymbolicLink()) throw Error("资源目录含符号链接：" + p);
    return !path.basename(p).startsWith(".");
  }});
} else fs.mkdirSync(assets);
write(bundle+"/Controls.json",args.controls ? JSON.parse(fs.readFileSync(args.controls,"utf8")) : {});
for (const b of builds) {
  const triple = "aarch64-apple-" + platforms[b];
  run("env","FAUX_STATIC_RUNTIME=1","FAUX_STRUCTURED_ONLY=1",
      "cargo","build","-j","5","--locked","--release","--manifest-path",manifest,
      "--target",triple,"--features","gpu","-p","faux-apple");
  const lib = path.join(out,"lib",triple);
  fs.mkdirSync(lib,{recursive:true});
  fs.copyFileSync(path.join(target,triple,"release/libfaux_apple.a"),path.join(lib,"libfaux_apple.a"));
}
// 高刷新率开关没有对应的自动生成项，由 Xcode 从这份文件合并。
fs.writeFileSync(path.join(content,"Phone.plist"),`<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CADisableMinimumFrameDurationOnPhone</key><true/></dict></plist>
`);
const settings = {
  ARCHS:"arm64",SWIFT_VERSION:"5.0",GENERATE_INFOPLIST_FILE:"YES",
  INFOPLIST_KEY_CFBundleDisplayName:args.name, PRODUCT_BUNDLE_IDENTIFIER:args.id || "org.faux.surface",
  SWIFT_OBJC_BRIDGING_HEADER:bundle+"/Surface.h",
  OTHER_LDFLAGS:"-lfaux_apple -framework Metal -framework QuartzCore -framework CoreGraphics -framework CoreText",
  MARKETING_VERSION:"1.0",CURRENT_PROJECT_VERSION:"1",
  "LIBRARY_SEARCH_PATHS[sdk=macosx*]":'"$(SRCROOT)/lib/aarch64-apple-darwin"',
  "LIBRARY_SEARCH_PATHS[sdk=iphoneos*]":'"$(SRCROOT)/lib/aarch64-apple-ios"',
  "LIBRARY_SEARCH_PATHS[sdk=iphonesimulator*]":'"$(SRCROOT)/lib/aarch64-apple-ios-sim"'
};
const app = {type:"application", scheme:{},sources:[
  {path:bundle+"/App"}, ...["Assets","Mods"].map(name=>({
    path:bundle+"/"+name,type:"folder",buildPhase:"resources"
  })),{path:bundle+"/Controls.json",buildPhase:"resources"}
]};
write("project.yml",{name:"Surface",options:{deploymentTarget:{iOS:"16.0",macOS:"13.0"}},settings,targets:{
  SurfaceMac:{...app,platform:"macOS"},
  SurfacePhone:{...app,platform:"iOS",settings:{
    TARGETED_DEVICE_FAMILY:"1",INFOPLIST_KEY_UILaunchScreen_Generation:"YES",
    INFOPLIST_KEY_UIApplicationSceneManifest_Generation:"YES",
    INFOPLIST_FILE:bundle+"/Phone.plist",
    INFOPLIST_KEY_UISupportedInterfaceOrientations:"UIInterfaceOrientationLandscapeLeft UIInterfaceOrientationLandscapeRight"
  }}
}});
run("xcodegen","generate");
