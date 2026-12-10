"""Spec 0076 baseline: main-session waits and per-subagent breakdown.

Usage: cd ~/.claude/projects && python3 <path>/measure_breakdown.py (reads ./*bonum*/ transcripts)
"""
import json,glob,collections,re,os,sys
sys.path.insert(0,__import__('os').path.dirname(__file__))
from measure_sessions import ts,toolcat
# main sessions with peer waits
T=collections.Counter();N=collections.Counter()
classify=collections.Counter(); encargo=collections.Counter(); skills=collections.Counter(); planwait=[]
navcmd=collections.Counter()
for f in glob.glob('./*bonum*/*.jsonl'):
    ev=[]
    for l in open(f):
        try:o=json.loads(l)
        except: continue
        if o.get('type') in('user','assistant') and o.get('timestamp'): ev.append(o)
    ev.sort(key=lambda o:o['timestamp']); prev=None; tools={}; raw={}
    for o in ev:
        t=ts(o['timestamp']); dt=(t-prev) if prev else 0; prev=t
        m=o.get('message') or {}; c=m.get('content')
        if o['type']=='assistant':
            T['model (main)']+=min(dt,900)
            if isinstance(c,list):
                for b in c:
                    if b.get('type')=='tool_use':
                        i=b.get('input') or {}
                        tools[b['id']]=toolcat(b['name'],i); raw[b['id']]=(b['name'],i)
                        if b['name']=='Agent':
                            p=(i.get('prompt') or '').lstrip()[:40]
                            k='nivel-0' if p.startswith('nivel-0') else 'workplan' if p.startswith('workplan') else 'spec' if p.startswith('spec:') else 'otro'
                            encargo[(i.get('subagent_type'),k)]+=1
                        if b['name']=='Skill': skills[i.get('skill') or i.get('command')]+=1
                        if b['name']=='Bash':
                            for mm in re.finditer(r'navori ([a-z-]+)( [a-z-]+)?',i.get('command') or ''): navcmd[mm.group(0)]+=1
        else:
            res=[b for b in c if isinstance(b,dict) and b.get('type')=='tool_result'] if isinstance(c,list) else []
            kind=(o.get('origin') or {}).get('kind')
            if res:
                id=res[0].get('tool_use_id'); cat=tools.get(id,'?')
                # human confirm waits capped at 10 min as active
                T[cat]+=min(dt,600); N[cat]+=1; T['_over10m_tool']+=max(0,dt-600)
                nm,i=raw.get(id,('',{}))
                if nm=='Bash' and 'navori plan classify' in (i.get('command') or ''):
                    txt=json.dumps(res[0].get('content'))
                    mm=re.search(r'(?:level|nivel)\W{0,6}(\d)',txt,re.I); classify[mm.group(1) if mm else 'na']+=1
            elif kind in('peer','task-notification'):
                T['wait subagent/peer']+=min(dt,1800); N['wait subagent/peer']+=1
            elif kind=='human':
                N['human']+=1
                if dt<=600: T['human<=10m']+=dt
                else: T['_idle']+=dt
            else: T['meta']+=min(dt,60)
act=sum(v for k,v in T.items() if not k.startswith('_'))
print(f'MAIN active_h={act/3600:.1f}')
for k,v in sorted(T.items(),key=lambda x:-x[1]):
    if v<120: continue
    n=N.get(k,0); print(f'{v/3600:7.2f}h {100*v/act:5.1f}% n={n:5d} avg={v/n if n else 0:6.1f}s {k}')
print('classify levels',classify); print('encargos',encargo.most_common()); print('skills',skills.most_common(20)); print('navori cmds',navcmd.most_common(30))
# subagents by type
by=collections.defaultdict(lambda: collections.Counter()); dur=collections.defaultdict(list); ctx=collections.defaultdict(list); calls=collections.defaultdict(list)
for mf in glob.glob('./*bonum*/*/subagents/*.meta.json'):
    at=json.load(open(mf)).get('agentType'); f=mf.replace('.meta.json','.jsonl')
    if not os.path.exists(f): continue
    ev=[]
    for l in open(f):
        try:o=json.loads(l)
        except: continue
        if o.get('type') in('user','assistant') and o.get('timestamp'): ev.append(o)
    if not ev: continue
    ev.sort(key=lambda o:o['timestamp']); prev=None; tools={}; first=None; seen=set(); tot=0
    for o in ev:
        t=ts(o['timestamp']); dt=min((t-prev) if prev else 0,1800); prev=t; tot+=dt
        m=o.get('message') or {}; c=m.get('content')
        if o['type']=='assistant':
            by[at]['model']+=dt
            if m.get('id') not in seen:
                seen.add(m.get('id')); u=m.get('usage') or {}
                x=u.get('input_tokens',0)+u.get('cache_creation_input_tokens',0)+u.get('cache_read_input_tokens',0)
                if first is None and x: first=x
                by[at]['out_tok']+=u.get('output_tokens',0)
            if isinstance(c,list):
                for b in c:
                    if b.get('type')=='tool_use': tools[b['id']]=toolcat(b['name'],b.get('input') or {})
        else:
            res=[b for b in c if isinstance(b,dict) and b.get('type')=='tool_result'] if isinstance(c,list) else []
            by[at][tools.get(res[0].get('tool_use_id'),'?') if res else 'meta']+=dt
    dur[at].append(tot); calls[at].append(len(seen))
    if first: ctx[at].append(first)
print()
for at in sorted(dur,key=lambda a:-sum(dur[a])):
    d=sorted(dur[at]); c=sorted(ctx[at]); k=sorted(calls[at])
    print(f'== {at}: n={len(d)} total={sum(d)/3600:.1f}h median={d[len(d)//2]/60:.1f}m p90={d[int(len(d)*.9)]/60:.1f}m first_ctx_med={c[len(c)//2] if c else 0} api_calls_med={k[len(k)//2]} out_tok={by[at]["out_tok"]}')
    tt=sum(v for kk,v in by[at].items() if kk!='out_tok')
    print('   ',', '.join(f'{kk} {100*v/tt:.0f}%' for kk,v in sorted(by[at].items(),key=lambda x:-x[1]) if kk!='out_tok' and v/tt>0.02))
