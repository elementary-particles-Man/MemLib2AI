#!/usr/bin/env python3
import argparse, json, os, pathlib, re, sys
sys.path.insert(0, str(pathlib.Path(__file__).parent))
from exporter_parser import parse
def root(): return pathlib.Path(os.environ.get('ML_ROOT',pathlib.Path.home()/'MemoryLibrary'))
def safe(s): return re.sub(r'[^A-Za-z0-9._-]+','_',s)[:80] or 'unknown'
def main():
 ap=argparse.ArgumentParser(); ap.add_argument('--all',action='store_true'); ap.parse_args(); r=root(); n=0
 cat=r/'catalog/sources.jsonl'
 for line in cat.read_text(encoding='utf-8').splitlines() if cat.exists() else []:
  rec=json.loads(line); h=rec['source_sha256']; src=next(iter(sorted((r/'sources'/h).glob('original.*'))),None)
  if not src: continue
  data=src.read_bytes(); parsed=parse(data); key=safe(pathlib.Path(rec['relative_path']).stem)+'-'+h[:12]; d=r/'normalized'/key; d.mkdir(parents=True,exist_ok=True)
  md=[f"# Conversation: {parsed['original_title'] or pathlib.Path(rec['relative_path']).stem}", '', f"## Session: {h[:12]}", '']
  for m in parsed['messages']:
   body=data[m['body_byte_start']:m['body_byte_end']].decode('utf-8','replace').rstrip('\r\n')
   md += [f"### Turn {m['ordinal']}: {m['role']}", f"- node_id: {m['node_id']}", f"- timestamp: {m['timestamp_raw'] if m['timestamp_raw'] else 'null'}", f"- model: {m['model_raw'] if m['model_raw'] else 'null'}", f"- source_sha256: {h}", f"- source_byte_range: {m['byte_start']}:{m['byte_end']}", '', '> '+body.replace('\n','\n> '), '']
  (d/'conversation.md').write_text('\n'.join(md),encoding='utf-8')
  sm={'source_map_version':'2.0.0','source_sha256':h,'source_size':len(data),'original_title':parsed['original_title'],'detected_format':parsed['detected_format'],'parser_version':parsed['parser_version'],'header_ranges':parsed['header_ranges'],'metadata':parsed['metadata'],'messages':parsed['messages'],'uncovered_ranges':parsed['header_ranges'],'node_mapping':{m['node_id']:{'ordinal':m['ordinal'],'source_sha256':h,'byte_start':m['byte_start'],'byte_end':m['byte_end']} for m in parsed['messages']},'parse_warnings':parsed['parse_warnings'],'source_path':str(src)}
  (d/'source-map.json').write_text(json.dumps(sm,ensure_ascii=False,indent=2)+'\n',encoding='utf-8'); n+=1
  print(json.dumps({'normalized':n,'index_status':'SKIPPED_BLOCKED','reason':'PageIndex SDK/API credentials not configured','last_detected_format':parsed['detected_format'],'last_message_count':len(parsed['messages'])},ensure_ascii=False))
if __name__=='__main__': main()
