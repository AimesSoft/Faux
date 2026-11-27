"""只打包扩展运行所需文件；不依赖 npm 或网络。"""

import json
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

root = Path(__file__).resolve().parent
config = json.loads((root / 'package.json').read_text())
version = config['version']
target = root / f"{config['name']}-{version}.vsix"
manifest = f'''<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011">
  <Metadata><Identity Language="zh-CN" Id="{config['name']}" Version="{version}" Publisher="{config['publisher']}"/>
    <DisplayName>{config['displayName']}</DisplayName><Description>{config['description']}</Description>
    <Categories>Programming Languages</Categories><Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="{config['engines']['vscode']}"/>
    </Properties></Metadata>
  <Installation><InstallationTarget Id="Microsoft.VisualStudio.Code"/></Installation>
  <Dependencies/><Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/>
    <Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true"/>
  </Assets>
</PackageManifest>'''
types = {'json': 'application/json', 'js': 'application/javascript', 'md': 'text/markdown', 'vsixmanifest': 'text/xml'}
with ZipFile(target, 'w', ZIP_DEFLATED) as archive:
    archive.writestr('[Content_Types].xml', '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                     + ''.join(f'<Default Extension="{ext}" ContentType="{mime}"/>' for ext, mime in types.items()) + '</Types>')
    archive.writestr('extension.vsixmanifest', manifest)
    for name in ['package.json', 'extension.js', 'check.js', 'language-configuration.json',
                 'syntaxes/faux.tmLanguage.json', 'snippets/faux.json', 'README.md']:
        archive.write(root / name, f'extension/{name}')
print(f'已生成 {target.name}')
