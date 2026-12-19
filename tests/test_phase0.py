import hashlib, json, os, pathlib, subprocess, tempfile, zipfile
HERE=pathlib.Path(__file__).resolve().parents[1]; env=os.environ.copy()
with tempfile.TemporaryDirectory() as td:
 root=pathlib.Path(td)/'MemoryLibrary'; inp=pathlib.Path(td)/'input'; inp.mkdir(); (inp/'chat.json').write_bytes(b'\xef\xbb\xbf'+json.dumps({'messages':[{'role':'user','content':'first'},{'role':'assistant','content':'decision'}]},ensure_ascii=False).encode()); (inp/'skip.bin').write_bytes(b'no')
 env['ML_ROOT']=str(root); run=lambda s: subprocess.run(['python3',str(HERE/'scripts'/s)],cwd=HERE,env=env,text=True,capture_output=True,check=True)
 subprocess.run(['bash',str(HERE/'scripts/bootstrap.sh')],env=env,check=True,capture_output=True); first=json.loads(subprocess.run(['python3',str(HERE/'scripts/import-logs.py'),str(inp)],env=env,text=True,capture_output=True,check=True).stdout); second=json.loads(subprocess.run(['python3',str(HERE/'scripts/import-logs.py'),str(inp)],env=env,text=True,capture_output=True,check=True).stdout); assert first['imported']==1 and second['deduplicated']==1
 run('build-index.py'); run('pack-memory.py'); run('pack-memory.py'); assert len((root/'catalog/packs.jsonl').read_text().splitlines())==1; src=next((root/'sources').glob('*/original.json')); assert hashlib.sha256(src.read_bytes()).hexdigest()==next((root/'catalog/sources.jsonl').open()).split('"source_sha256": "')[1].split('"')[0]
 z=next((root/'packs').glob('*.zip')); names=zipfile.ZipFile(z).namelist(); assert 'manifest.json' in names and 'raw/original/original.json' in names and 'integrity/SHA256SUMS' in names
 print('PASS phase0 import/dedup/normalize/pack/sha256/zip')
