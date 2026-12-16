"""Turn real `tuifana demo` output into compact JSON for the landing page. Usage: gen_renders.py BIN OUTDIR"""
import json,re,subprocess,sys,pathlib
binp,out=sys.argv[1],pathlib.Path(sys.argv[2]); out.mkdir(parents=True,exist_ok=True)
tok=re.compile(r'\x1b\[([\d;]*)m|([^\x1b]+)')
for theme in('kaamos','paper','mono'):
    pal,idx={},[]
    def c(v):
        if v not in pal: pal[v]=len(idx); idx.append(v)
        return pal[v]
    frames={}
    for w in range(48,161,8):
        t=subprocess.run([binp,'demo','--width',str(w),'--theme',theme,'--format','ansi','--color-mode','truecolor'],capture_output=True,text=True,check=True).stdout
        rows=[]
        for line in t.rstrip('\n').split('\n'):
            fg=bg=None;b=0;runs=[]
            for m in tok.finditer(line):
                if m.group(2) is not None: runs.append([m.group(2),c(fg or ''),c(bg or ''),b]); continue
                p=[int(x or 0) for x in m.group(1).split(';')];i=0
                while i<len(p):
                    if p[i]==0: fg=bg=None;b=0
                    elif p[i]==1: b|=1
                    elif p[i]==7: b|=2
                    elif p[i] in(38,48) and p[i+1]==2:
                        h='#%02x%02x%02x'%tuple(p[i+2:i+5])
                        if p[i]==38: fg=h
                        else: bg=h
                        i+=4
                    i+=1
            rows.append(runs)
        frames[w]=rows
    f=out/f'demo-{theme}.json'; f.write_text(json.dumps({'colors':idx,'frames':frames},ensure_ascii=False,separators=(',',':')))
    print(f,f.stat().st_size,len(idx),idx[:14])
