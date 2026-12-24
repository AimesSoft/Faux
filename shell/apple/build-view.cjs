const fs = require('node:fs');
const path = require('node:path');
const view = path.resolve(__dirname, '../../demo/view');
const output = path.resolve(__dirname, 'out/Web');
const dependencies = fs.existsSync(`${view}/node_modules/esbuild`) ? view : `${__dirname}/out/deps`;
const esbuild = require(require.resolve('esbuild', { paths: [dependencies] }));
const adapter = path.resolve(__dirname, process.argv[2]);

async function build() {
  const result = await esbuild.build({
    entryPoints: [`${view}/src/main.js`], bundle: true, minify: true, format: 'iife',
    outfile: `${output}/dist/view.js`, metafile: true, nodePaths: [`${dependencies}/node_modules`],
    plugins: [{ name: 'apple', setup(build) {
      build.onResolve({ filter: /^\.\/sim\.js$/ }, () => ({ path: adapter }));
    } }],
  });
  if (Object.keys(result.metafile.inputs).some(file => /\.wasm$|\.fx$|demo\/view\/src\/sim\.js$/.test(file))) {
    throw new Error('原生画面中出现了模拟代码');
  }
  fs.copyFileSync(`${__dirname}/view/mobile.css`, `${output}/mobile.css`);
  fs.writeFileSync(`${output}/index.html`, fs.readFileSync(`${view}/index.html`, 'utf8')
    .replace('</head>', '<link rel="stylesheet" href="mobile.css"></head>')
    .replace('源码在这个页面里编译、解释执行', '本体预编译，模组在装载时选版')
    .replace('<aside class="hud modlist"', '<input type="checkbox" id="show-mods"><label class="hud mod-switch" for="show-mods">模组</label><aside class="hud modlist"'));
}
build().catch(error => { console.error(error); process.exitCode = 1; });
