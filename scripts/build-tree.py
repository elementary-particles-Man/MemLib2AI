#!/usr/bin/env python3
import argparse, datetime as dt, hashlib, json, os, pathlib, platform
def root(): return pathlib.Path(os.environ.get('ML_ROOT',pathlib.Path.home()/'MemoryLibrary'))
def main():
 ap=argparse.ArgumentParser(); ap.add_argument('--source-sha'); ap.add_argument('--all',action='store_true'); a=ap.parse_args(); r=root(); made=0
 cat=r/'catalog/sources.jsonl'
 for line in cat.read_text(encoding='utf-8').splitlines() if cat.exists() else []:
  rec=json.loads(line)
  if a.source_sha and rec['source_sha256']!=a.source_sha: continue
  src=next(iter(sorted((r/'sources'/rec['source_sha256']).glob('original.*'))),None)
  if not src: continue
  data=src.read_bytes(); actual=hashlib.sha256(data).hexdigest()
  if actual!=rec['source_sha256']: raise SystemExit(f"source hash mismatch: {rec['source_sha256']}")
  nd=next(iter(sorted((r/'normalized').glob('*-'+actual[:12]))),None)
  sm=json.loads((nd/'source-map.json').read_text(encoding='utf-8')) if nd else None
  if not sm: continue
  out=r/'trees'/actual[:16]; out.mkdir(parents=True,exist_ok=True); nodes=[]
  for m in sm['messages']:
   pid=f"pi-msg-{m['ordinal']:06d}-{actual[:8]}"; nodes.append({'node_id':pid,'title':f"Turn {m['ordinal']} ({m['role']})",'type':'message','children':[],'source':{'stable_node_id':m['node_id'],'ordinal':m['ordinal'],'role':m['role'],'source_sha256':actual,'byte_start':m['byte_start'],'byte_end':m['byte_end'],'body_byte_start':m['body_byte_start'],'body_byte_end':m['body_byte_end']}})
  tree={'tree_schema_version':'local-structural-tree-v1','tree_namespace':'memlib2ai-local','root':{'node_id':f'pi-conversation-{actual[:8]}','title':sm.get('original_title') or rec['relative_path'],'type':'conversation','children':nodes},'source_sha256':actual,'source_size':len(data),'generated_at':dt.datetime.now(dt.timezone.utc).isoformat()}
  mapping={'mapping_schema_version':'1.0.0','source_sha256':actual,'tree_namespace':'memlib2ai-local','nodes':{n['node_id']:n['source'] for n in nodes}}
  (out/'tree.json').write_text(json.dumps(tree,ensure_ascii=False,indent=2)+'\n'); (out/'mapping.json').write_text(json.dumps(mapping,ensure_ascii=False,indent=2)+'\n'); (out/'environment.json').write_text(json.dumps({'python':platform.python_version(),'platform':platform.platform(),'index_status':'SKIPPED_BLOCKED','reason':'official PageIndex package unavailable or not configured','generated_at':tree['generated_at']},ensure_ascii=False,indent=2)+'\n'); made+=1
if __name__=='__main__': main()
