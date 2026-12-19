#!/usr/bin/env python3
import argparse, hashlib, json, os, pathlib
def root(): return pathlib.Path(os.environ.get('ML_ROOT',pathlib.Path.home()/'MemoryLibrary'))
def main():
 ap=argparse.ArgumentParser(); ap.add_argument('--source-sha',required=True); ap.add_argument('--literal'); ap.add_argument('--node-id'); ap.add_argument('--ordinal',type=int); a=ap.parse_args(); r=root(); key=a.source_sha[:16]; tree=json.loads((r/'trees'/key/'tree.json').read_text()); mapping=json.loads((r/'trees'/key/'mapping.json').read_text())['nodes']; src=next(iter(sorted((r/'sources'/a.source_sha).glob('original.*'))),None); data=src.read_bytes(); assert hashlib.sha256(data).hexdigest()==a.source_sha; results=[]
 for pid,m in mapping.items():
  if a.node_id and m['stable_node_id']!=a.node_id: continue
  if a.ordinal and m['ordinal']!=a.ordinal: continue
  body=data[m['body_byte_start']:m['body_byte_end']]
  if a.literal is not None and a.literal.encode('utf-8') not in body: continue
  results.append({'node_id':pid,**m,'body_utf8':body.decode('utf-8','replace')})
 print(json.dumps({'tree_namespace':tree.get('tree_namespace','memlib2ai-local'),'results':results},ensure_ascii=False,indent=2))
if __name__=='__main__': main()
