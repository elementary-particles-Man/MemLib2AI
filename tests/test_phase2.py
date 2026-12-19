import hashlib, json, os, pathlib, subprocess
ROOT=pathlib.Path(os.environ.get('ML_ROOT',pathlib.Path.home()/'MemoryLibrary')); h='01bf27fa29b96f7a29443a765e46ab516c4dde2e70b924e7424631755986f913'; src=next((ROOT/'sources'/h).glob('original.*')); data=src.read_bytes(); sm=json.loads(next((ROOT/'normalized').glob('*-'+h[:12])) .joinpath('source-map.json').read_text()); tree=json.loads((ROOT/'trees'/h[:16]/'tree.json').read_text()); mapping=json.loads((ROOT/'trees'/h[:16]/'mapping.json').read_text())['nodes']
assert hashlib.sha256(data).hexdigest()==h and len(sm['messages'])==198 and len(tree['root']['children'])==198 and len(mapping)==198
for m in sm['messages']:
 assert 0<=m['byte_start']<=m['body_byte_start']<=m['body_byte_end']<=len(data)
 assert data[m['byte_start']:m['byte_end']].startswith(m['raw_marker'].encode())
 assert m['node_id'] in {x['stable_node_id'] for x in mapping.values()}
for term in ['世界79起動','Muse','計算型SSD']:
 out=subprocess.check_output(['python3','MemLib2AI/scripts/query.py','--source-sha',h,'--literal',term],env=os.environ,text=True); result=json.loads(out)['results']; assert result and all(x['source_sha256']==h for x in result)
print('PASS phase2 198-node tree/mapping/ranges/literal roundtrip')
