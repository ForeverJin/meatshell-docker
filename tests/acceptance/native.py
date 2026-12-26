import re,subprocess,base64,pathlib
s=pathlib.Path('src/automation/impls/terminal.rs').read_text()
for exe,head,args,tests in [
('cmd','(call )',['/d','/q','/v:on'],[('echo one',0),('echo.&echo two',0),('cmd /c exit 7',7)]),
('powershell','$global:',['-NoProfile','-NonInteractive','-Command','-'],[('cmd /c exit 7',7),('cmd /c exit 7; Write-Output ok',7),("throw 'bad'",1),("Write-Error 'bad'",1),('Get-Item Z:\\ms-missing-123',1),("Write-Output 'ok'",0)]),
('pwsh','$global:',['-NoProfile','-NonInteractive','-Command','-'],[('cmd /c exit 7',7),('cmd /c exit 7; Write-Output ok',7),("Write-Error 'bad'",1),("Write-Output 'ok'",0)])]:
 line=next(x for x in s.splitlines() if 'format!("'+head in x).split('format!("')[1].rsplit('"',1)[0].encode().decode('unicode_escape')
 frames=''.join(line.format(cmd=c,key='MS'+str(i),body=base64.b64encode(c.encode()).decode()) for i,(c,e) in enumerate(tests))
 frames=(("prompt $+\r\n"+''.join(line.format(cmd=c,key='PRE'+str(i)) for i,c in enumerate(['chcp','ver >nul']))) if exe=='cmd' else "$ProgressPreference='SilentlyContinue';$ErrorActionPreference='Stop';[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)\r\n")+frames
 p=subprocess.run([exe,*args],input=frames.encode(),capture_output=True,timeout=20)
 out=p.stdout.decode('utf8','replace')
 print(exe)
 if exe=='cmd':
  for i,expected in enumerate(['one\r\n','\r\ntwo\r\n','']):
   prev='PRE1' if i==0 else 'MS'+str(i-1)
   raw=out.split(prev+'#')[1].split('MS'+str(i)+':')[0]
   print("CMD",i,repr(raw),raw.removeprefix('\r\n')==expected)
 for i,(c,e) in enumerate(tests):
  m=re.search('MS'+str(i)+r':(-?\d+):',out)
  print(c,e,m[1] if m else 'missing')
