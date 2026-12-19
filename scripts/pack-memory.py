#!/usr/bin/env python3
import argparse, hashlib, json, os, pathlib, shutil, subprocess, tempfile, zipfile
def root(): return pathlib.Path(os.environ.get('ML_ROOT',pathlib.Path.home()/'MemoryLibrary'))
def digest(p):
 h=hashlib.sha256();
 with p.open('rb') as f:
  for b in iter(lambda:f.read(1048576),b''): h.update(b)
 return h.hexdigest()
def main():
 ap=argparse.ArgumentParser(); ap.add_argument('--all',action='store_true'); ap.add_argument('--format',choices=['zip','tar.zst'],default='zip'); ap.add_argument('--version',default='phase0'); a=ap.parse_args(); r=root(); (r/'catalog').mkdir(exist_ok=True); catalog=r/'catalog/packs.jsonl'; known={json.loads(x)['pack_id'] for x in catalog.read_text().splitlines() if x} if catalog.exists() else set(); made=0
 for d in sorted((r/'normalized').glob('*')):
  sm=d/'source-map.json'
  if not sm.exists(): continue
  meta=json.loads(sm.read_text()); pid='conversation-memory-'+meta['source_sha256'][:16]+'-'+a.version
  if pid in known: continue
  stage=pathlib.Path(tempfile.mkdtemp(prefix='pack-',dir=str(r)))
  try:
   (stage/'raw/original').mkdir(parents=True); (stage/'index').mkdir(); (stage/'integrity').mkdir(); src=pathlib.Path(meta['source_path']); shutil.copy2(src,stage/'raw/original'/src.name); shutil.copy2(sm,stage/'index/source-map.json'); shutil.copy2(d/'conversation.md',stage/'index/conversation.md')
   page=r/'trees'/meta['source_sha256'][:16]
   if page.exists():
    (stage/'index/trees').mkdir(parents=True)
    for p in page.glob('*.json'): shutil.copy2(p,stage/'index/trees'/p.name)
   env=json.loads((page/'environment.json').read_text()) if (page/'environment.json').exists() else {}; mapping=json.loads((page/'mapping.json').read_text()) if (page/'mapping.json').exists() else {}; official=(page/'tree.json').exists() and env.get('index_status')=='PASS' and mapping.get('status')=='PASS' and mapping.get('source_sha256')==meta['source_sha256'] and mapping.get('mapped_message_count')==198; status='LOCAL_STRUCTURAL_ONLY'; manifest={'pack_id':pid,'scope':'conversation-memory','source_ids':[meta['source_sha256']],'index_status':status,'tree_schema_version':'local-structural-tree-v1','adapter_version':'exporter-parser-v1','search_status':'literal_cli_available','index_verification':{'official_tree_sha256':env.get('output_tree_sha256'),'official_mapping_status':mapping.get('status'),'mapped_message_count':mapping.get('mapped_message_count'),'unmapped_official_node_count':mapping.get('unmapped_official_node_count')},'archive_format':a.format}; (stage/'manifest.json').write_text(json.dumps(manifest,indent=2)+'\n')
   sums=[]
   for p in sorted(x for x in stage.rglob('*') if x.is_file()): sums.append(f'{digest(p)}  {p.relative_to(stage).as_posix()}')
   (stage/'integrity/SHA256SUMS').write_text('\n'.join(sums)+'\n'); archive=r/'packs'/(pid+('.zip' if a.format=='zip' else '.tar.zst')); archive.parent.mkdir(exist_ok=True)
   if a.format=='zip':
    with zipfile.ZipFile(archive,'w',zipfile.ZIP_DEFLATED) as z:
     for p in sorted(stage.rglob('*')):
      if p.is_file(): z.write(p,p.relative_to(stage).as_posix())
   else: subprocess.run(['tar','--zstd','-cf',str(archive),'-C',str(stage),'.'],check=True)
   rec={'pack_id':pid,'scope':'conversation-memory','content_sha256':digest(archive),'archive_format':a.format,'pack_path':str(archive),'source_ids':[meta['source_sha256']],'index_status':status}
   with catalog.open('a',encoding='utf-8') as f: f.write(json.dumps(rec,sort_keys=True)+'\n')
   known.add(pid)
   made+=1
  finally: shutil.rmtree(stage,ignore_errors=True)
 print(json.dumps({'packs':made,'archive_format':a.format,'tar_zst':'created' if a.format=='tar.zst' else 'unverified'}))
if __name__=='__main__': main()
