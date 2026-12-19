#!/usr/bin/env python3
import argparse, datetime as dt, hashlib, json, os, pathlib
SUPPORTED={'.md','.txt','.json','.html'}
def root(): return pathlib.Path(os.environ.get('ML_ROOT',pathlib.Path.home()/'MemoryLibrary'))
def main():
    ap=argparse.ArgumentParser(); ap.add_argument('input',type=pathlib.Path); a=ap.parse_args(); out=root(); out.mkdir(parents=True,exist_ok=True)
    cat=out/'catalog/sources.jsonl'; cat.parent.mkdir(parents=True,exist_ok=True); known={}
    if cat.exists():
        for line in cat.read_text(encoding='utf-8').splitlines():
            if line: x=json.loads(line); known[x['source_sha256']]=x
    imported=dedup=0; rejected=[]; unsupported=[]
    files=[a.input] if a.input.is_file() else sorted(p for p in a.input.rglob('*') if p.is_file())
    with cat.open('a',encoding='utf-8') as cf:
      for p in files:
        if p.suffix.lower() not in SUPPORTED: unsupported.append(str(p)); continue
        data=p.read_bytes()
        try: data.decode('utf-8-sig')
        except UnicodeDecodeError as e: rejected.append({'path':str(p),'reason':'unsupported_encoding','detail':str(e)}); continue
        h=hashlib.sha256(data).hexdigest()
        if h in known: dedup+=1; continue
        d=out/'sources'/h; d.mkdir(parents=True); original=d/('original'+p.suffix.lower()); original.write_bytes(data)
        relative=p.name if a.input.is_file() else p.relative_to(a.input).as_posix()
        rec={'source_id':h,'source_sha256':h,'relative_path':relative,'size_bytes':len(data),'imported_at':dt.datetime.now(dt.timezone.utc).isoformat(),'source_type':p.suffix.lower()[1:],'encoding':'utf-8','bom':data.startswith(b'\xef\xbb\xbf'),'newline':'crlf' if b'\r\n' in data else 'lf','original_path':str(original)}
        cf.write(json.dumps(rec,ensure_ascii=False,sort_keys=True)+'\n'); known[h]=rec; imported+=1
    print(json.dumps({'imported':imported,'deduplicated':dedup,'unsupported':unsupported,'rejected':rejected},ensure_ascii=False,sort_keys=True))
if __name__=='__main__': main()
