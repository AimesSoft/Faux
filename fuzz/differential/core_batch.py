"""复用快照中 fauxcore 的完整入口，只把多次独立启动变成逐行调用。"""
from pathlib import Path
import subprocess
import sys

formal, output = map(Path, sys.argv[1:3])
front = sys.argv[3:] == ['--front']
source = (formal/('Main.lean' if front else 'Faux/Core/Main.lean')).read_text()
assert source.count('def main (args') == 1
source = source.replace('def main (args', 'def executeCase (args') + '''
def main : IO Unit := do
  let input ← IO.getStdin
  let output ← IO.getStdout
  repeat
    let line ← input.getLine
    if line.isEmpty then break
    try
      executeCase (line.trimAscii.toString.splitOn "\\t")
    catch err =>
      output.putStrLn (Json.compress (Json.mkObj [("error", toJson err.toString)]))
    output.putStrLn "END"
    output.flush
'''
output.mkdir(parents=True, exist_ok=True)
if front:
    source = source.replace('      executeCase (line.trimAscii.toString.splitOn "\\t")', '      let code ← executeCase (line.trimAscii.toString.splitOn "\\t")\n      output.putStrLn s!"STATUS {code}"').replace('output.putStrLn (Json.compress (Json.mkObj [("error", toJson err.toString)]))','throw err')
(output/'Batch.lean').write_text(source)
def build(*args): subprocess.run(['lake','env',*args],cwd=formal,check=True)
build('lean','-R',str(output),'-c',str(output/'Batch.c'),str(output/'Batch.lean'))
build('leanc','-O2','-c',str(output/'Batch.c'),'-o',str(output/'Batch.o'))
response = (formal/'.lake/build/bin'/('fauxfront.rsp' if front else 'fauxcore.rsp')).read_text().splitlines()
assert 'Main.c.o' in response[0]
(output/'link.rsp').write_text('\n'.join([f'"{output}/Batch.o"',*response[1:]]))
build('leanc','-o',str(output/'core-batch'),'@'+str(output/'link.rsp'))
