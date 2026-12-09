"""Spec 0076 baseline: time and stops per PR from Claude Code transcripts.

Usage: cd ~/.claude/projects && python3 <path>/measure_sessions.py ./*<repo>*/*.jsonl
"""
import json,sys,glob,os,re,collections
from datetime import datetime
def ts(s): return datetime.fromisoformat(s.replace('Z','+00:00')).timestamp()
def bashcat(c):
    c=c or ''
    R=[('gh pr create',r'gh pr create'),('git push',r'git push'),('git commit',r'git commit'),
       ('navori plan',r'navori plan'),('navori receipt/handoff',r'navori (receipt|handoff)'),
       ('navori gate',r'navori gate'),
       ('tests/lint/build',r'(npm|pnpm|yarn|bun|npx|bunx)\s+(run\s+)?(test|lint|build|typecheck|check|tsc|vitest|jest|eslint|playwright)|\b(vitest|jest|eslint|tsc|playwright|cargo test)\b'),
       ('CI watch',r'gh (pr checks|run (watch|view|list))|sleep \d'),
       ('gh pr merge',r'gh pr merge'),
       ('jira/acli',r'\bacli\b|jira'),
       ('navori other',r'\bnavori\b'),('gh other',r'\bgh\b'),('git other',r'\bgit\b')]
    for n,r in R:
        if re.search(r,c): return 'Bash:'+n
    return 'Bash:other'
def toolcat(name,inp):
    if name=='Bash': return bashcat(inp.get('command'))
    if name in('Task','Agent'): return 'Agent:'+str(inp.get('subagent_type'))
    if name.startswith('mcp__'): return 'mcp:'+name.split('__')[1]
    if name in('Read','Grep','Glob','LS'): return 'read/search'
    if name in('Edit','Write','MultiEdit','NotebookEdit'): return 'edit'
    return name
def analyze(path):
    ev=[]
    for l in open(path):
        try:o=json.loads(l)
        except: continue
        if o.get('type') in('user','assistant') and o.get('timestamp'): ev.append(o)
    ev.sort(key=lambda o:o['timestamp'])
    T=collections.Counter(); N=collections.Counter(); tools={}; prev=None
    tok=collections.Counter(); first_ctx=None; eff=collections.Counter(); human=0; details=[]
    seenmsg=set()
    for o in ev:
        t=ts(o['timestamp']); dt=(t-prev) if prev else 0; prev=t
        m=o.get('message') or {}
        c=m.get('content')
        if o['type']=='assistant':
            T['model']+=min(dt,900); 
            mid=m.get('id')
            if mid not in seenmsg:
                seenmsg.add(mid); u=m.get('usage') or {}
                ctx=u.get('input_tokens',0)+u.get('cache_creation_input_tokens',0)+u.get('cache_read_input_tokens',0)
                if first_ctx is None and ctx: first_ctx=ctx
                tok['out']+=u.get('output_tokens',0); tok['cache_read']+=u.get('cache_read_input_tokens',0); tok['cache_write']+=u.get('cache_creation_input_tokens',0); tok['in']+=u.get('input_tokens',0)
                N['api_calls']+=1
                eff[(m.get('model'),str(o.get('effort')))]+=1
            if isinstance(c,list):
                for b in c:
                    if b.get('type')=='tool_use': tools[b['id']]=toolcat(b['name'],b.get('input') or {}); 
        else:
            res=[b for b in c if isinstance(b,dict) and b.get('type')=='tool_result'] if isinstance(c,list) else []
            if res:
                cat=tools.get(res[0].get('tool_use_id'),'?')
                T[cat]+=dt; N[cat]+=1
                if dt>60: details.append((round(dt),cat))
            elif o.get('isMeta') or (o.get('origin') or {}).get('kind') not in (None,'human'):
                T['meta']+=min(dt,60)
            else:
                human+=1
                if dt<=600: T['human<=10m']+=dt
                else: T['idle>10m']+=dt
                N['human prompts']+=1
    return T,N,tok,first_ctx,eff
if __name__=='__main__':
    files=sys.argv[1:]
    TT=collections.Counter();NN=collections.Counter();TK=collections.Counter();EF=collections.Counter();fc=[]
    for f in files:
        T,N,tok,first,eff=analyze(f); TT+=T;NN+=N;TK+=tok;EF+=eff
        if first: fc.append(first)
    act=sum(v for k,v in TT.items() if k!='idle>10m')
    print(f'files={len(files)} active_h={act/3600:.1f} idle_h={TT["idle>10m"]/3600:.1f}')
    for k,v in sorted(TT.items(),key=lambda x:-x[1]):
        if k=='idle>10m' or v<60: continue
        n=NN.get(k,0)
        print(f'{v/3600:7.2f}h {100*v/act:5.1f}%  n={n:5d} avg={v/n if n else 0:6.1f}s  {k}')
    print('tokens',dict(TK)); print('api_calls',NN['api_calls'],'human prompts',NN['human prompts'])
    fc.sort(); 
    if fc: print('first ctx tokens: median',fc[len(fc)//2],'min',fc[0],'max',fc[-1])
    print('model/effort',EF.most_common(8))
